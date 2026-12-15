use anyhow::Result;
use database::test_fixtures::causal_library as support;
use database::{
    actions::cover_art as artwork,
    entities::{media_cover_art, media_files},
    sync::model::*,
};
use migration::catalog_identity;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Set, sea_query::Expr};
use support::{SqlLibrary, key};
use uuid::Uuid;

#[tokio::test]
async fn corrupt_body_repairs_same_row_and_rolls_back_on_failure() -> Result<()> {
    let local = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let file = Uuid::new_v4();
    let body = b"verified original".to_vec();
    let digest = blake3::hash(&body).to_hex().to_string();
    let id = catalog_identity::artwork(&digest);
    let Payload::Track(mut track) = support::track() else {
        unreachable!()
    };
    track.cover_art_id = Some(id);
    local
        .peer
        .write_local(key(Collection::Tracks, file), Some(Payload::Track(track)))
        .await?;
    assert_eq!(local.sync_store.pending_references().await?.len(), 1);
    let assignment = Artwork {
        digest: digest.clone(),
        size: body.len() as i64,
        primary_color: Some(42),
    };
    local
        .peer
        .write_local(
            key(Collection::Artworks, id),
            Some(Payload::Artwork(assignment.clone())),
        )
        .await?;
    assert!(local.sync_store.pending_references().await?.is_empty());
    let placeholder = media_cover_art::Entity::find()
        .filter(media_cover_art::Column::SourceUuid.eq(id.to_string()))
        .one(&local.db)
        .await?
        .unwrap();
    assert!(!placeholder.local_available);
    artwork::attach_received_body(
        &local.db,
        &local.sync_store.record_store(),
        id,
        &assignment,
        body.clone(),
    )
    .await?;
    let local_id = placeholder.id;
    assert_eq!(
        media_cover_art::Entity::find_by_id(local_id)
            .one(&local.db)
            .await?
            .unwrap()
            .binary,
        body
    );
    // Repair trusts matching metadata, so the corruption must also void the
    // recorded digest; an intact digest would skip the rewrite entirely.
    media_cover_art::Entity::update_many()
        .col_expr(
            media_cover_art::Column::Binary,
            Expr::value(vec![1_u8, 2, 3]),
        )
        .col_expr(
            media_cover_art::Column::ContentHash,
            Expr::value(None::<String>),
        )
        .filter(media_cover_art::Column::Id.eq(local_id))
        .exec(&local.db)
        .await?;
    let head = local.peer.head().await?;
    local.db.execute_unprepared("CREATE TRIGGER reject_art_repair BEFORE UPDATE OF binary ON media_cover_art BEGIN SELECT RAISE(ABORT, 'test'); END").await?;
    assert!(
        artwork::attach_received_body(
            &local.db,
            &local.sync_store.record_store(),
            id,
            &assignment,
            body.clone()
        )
        .await
        .is_err()
    );
    let row = media_cover_art::Entity::find_by_id(local_id)
        .one(&local.db)
        .await?
        .unwrap();
    assert_eq!(row.binary, vec![1, 2, 3]);
    assert_eq!(row.content_hash, None);
    assert!(artwork::verify_body(id, &digest, body.len() as u64, &row.binary).is_err());
    local
        .db
        .execute_unprepared("DROP TRIGGER reject_art_repair")
        .await?;
    artwork::attach_received_body(
        &local.db,
        &local.sync_store.record_store(),
        id,
        &assignment,
        body.clone(),
    )
    .await?;
    assert_eq!(
        media_cover_art::Entity::find_by_id(local_id)
            .one(&local.db)
            .await?
            .unwrap()
            .binary,
        body
    );
    assert_eq!(
        media_files::Entity::find()
            .one(&local.db)
            .await?
            .unwrap()
            .cover_art_uuid,
        Some(id.to_string())
    );
    assert_eq!(
        local.peer.head().await?,
        head,
        "body repair does not author metadata"
    );
    Ok(())
}

#[tokio::test]
async fn unrelated_local_body_does_not_satisfy_missing_artwork_reference() -> Result<()> {
    let local = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let stray_body = b"unrelated bytes".to_vec();
    let stray_digest = blake3::hash(&stray_body).to_hex().to_string();
    let stray_size = stray_body.len() as i64;
    let stray_id = catalog_identity::artwork(&stray_digest);
    let body = b"expected bytes".to_vec();
    let digest = blake3::hash(&body).to_hex().to_string();
    let expected = catalog_identity::artwork(&digest);
    media_cover_art::Entity::insert(media_cover_art::ActiveModel {
        file_hash: Set(format!("blake3:{stray_digest}")),
        binary: Set(stray_body),
        content_hash: Set(Some(stray_digest)),
        content_size: Set(Some(stray_size)),
        local_available: Set(true),
        source_uuid: Set(stray_id.to_string()),
        ..Default::default()
    })
    .exec(&local.db)
    .await?;
    let assignment = Artwork {
        digest: digest.clone(),
        size: body.len() as i64,
        primary_color: None,
    };
    assert!(
        artwork::attach_received_body(
            &local.db,
            &local.sync_store.record_store(),
            expected,
            &assignment,
            b"unrelated bytes".to_vec()
        )
        .await
        .is_err()
    );
    let Payload::Track(mut track) = support::track() else {
        unreachable!()
    };
    track.cover_art_id = Some(expected);
    local
        .peer
        .write_local(
            key(Collection::Tracks, Uuid::new_v4()),
            Some(Payload::Track(track)),
        )
        .await?;
    assert_eq!(local.sync_store.pending_references().await?.len(), 1);
    assert!(
        media_cover_art::Entity::find()
            .filter(media_cover_art::Column::SourceUuid.eq(expected.to_string()))
            .one(&local.db)
            .await?
            .is_none()
    );
    local
        .peer
        .write_local(
            key(Collection::Artworks, expected),
            Some(Payload::Artwork(assignment.clone())),
        )
        .await?;
    assert!(local.sync_store.pending_references().await?.is_empty());
    artwork::attach_received_body(
        &local.db,
        &local.sync_store.record_store(),
        expected,
        &assignment,
        body,
    )
    .await?;
    assert!(
        media_cover_art::Entity::find()
            .filter(media_cover_art::Column::SourceUuid.eq(expected.to_string()))
            .one(&local.db)
            .await?
            .unwrap()
            .local_available
    );
    Ok(())
}

#[tokio::test]
async fn early_timeouts_checkpoint_and_allow_later_artwork_to_succeed() -> Result<()> {
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::time::Instant;

    let local = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let mut artworks = Vec::new();
    for index in 0..20usize {
        let body = format!("artwork payload #{index:02}").into_bytes();
        let digest = blake3::hash(&body).to_hex().to_string();
        let id = catalog_identity::artwork(&digest);
        let assignment = Artwork {
            digest,
            size: body.len() as i64,
            primary_color: None,
        };
        local
            .peer
            .write_local(
                key(Collection::Artworks, id),
                Some(Payload::Artwork(assignment)),
            )
            .await?;
        artworks.push((id, body));
    }
    artworks.sort_by_key(|(id, _)| *id);

    let stalled: Arc<HashSet<Uuid>> = Arc::new(artworks[..16].iter().map(|(id, _)| *id).collect());
    let healthy: Arc<HashMap<Uuid, Vec<u8>>> = Arc::new(artworks[16..].iter().cloned().collect());

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server_task = tokio::spawn({
        let stalled = stalled.clone();
        let healthy = healthy.clone();
        async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let stalled = stalled.clone();
                let healthy = healthy.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(read) = stream.read(&mut buf).await else {
                        return;
                    };
                    let request = String::from_utf8_lossy(&buf[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or_default();
                    let id = path
                        .strip_prefix("/sync/artworks/")
                        .and_then(|raw| Uuid::parse_str(raw).ok());
                    if let Some(id) = id {
                        if stalled.contains(&id) {
                            tokio::time::sleep(Duration::from_secs(10)).await;
                            return;
                        }
                        if let Some(body) = healthy.get(&id) {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(header.as_bytes()).await;
                            let _ = stream.write_all(body).await;
                            let _ = stream.shutdown().await;
                            return;
                        }
                    }
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    let _ = stream.shutdown().await;
                });
            }
        }
    });

    let server_url = format!("http://{addr}");
    let client = http_request::reqwest::Client::builder()
        .no_proxy()
        .build()?;
    let store = local.sync_store.record_store();
    let mut cursor = http_request::sync::PageCursor::default();

    // Pass 1: A1..A8 exhaust their 1s per-item budget and complete as handled failures,
    // while A9..A16 are cut short by the 1.6s outer deadline and A17..A20 never start.
    // Even though no body attaches, the cursor must checkpoint past A1..A8.
    let (attached_1, pending_1) = artwork::fetch_missing(
        &local.db,
        &store,
        &server_url,
        &client,
        &mut cursor,
        Instant::now() + Duration::from_millis(1600),
    )
    .await?;
    assert_eq!(attached_1, 0);
    assert!(pending_1 >= 8);
    assert!(!cursor.is_complete());
    assert_eq!(
        cursor.after(),
        Some(artworks[7].0),
        "cursor must advance past the contiguous completed failures (A1..A8)"
    );

    // Pass 2: resumes at A9; A9..A16 exhaust their 1s per-item budget, and then
    // A17..A20 immediately succeed and attach.
    let (attached_2, _) = artwork::fetch_missing(
        &local.db,
        &store,
        &server_url,
        &client,
        &mut cursor,
        Instant::now() + Duration::from_millis(2500),
    )
    .await?;
    assert_eq!(attached_2, 4);
    assert!(cursor.is_complete());

    for (id, expected_body) in &artworks[16..] {
        let row = media_cover_art::Entity::find()
            .filter(media_cover_art::Column::SourceUuid.eq(id.to_string()))
            .one(&local.db)
            .await?
            .expect("healthy later artwork must be attached");
        assert!(row.local_available);
        assert_eq!(row.binary, *expected_body);
    }

    server_task.abort();
    Ok(())
}
