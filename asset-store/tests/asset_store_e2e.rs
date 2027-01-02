use std::io::{Cursor, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use asset_store::{
    ASSET_ID_SEMANTIC_TONE_285D, AssetFormat, AssetManifest, AssetManifestEntry, AssetStore,
    AssetStoreConfig, AssetStoreError, AssetTransport, DownloadPhase, DownloadPolicy,
    MANIFEST_SCHEMA_VERSION, ProgressSink, TransportDestination, TransportOutcome,
    validate_asset_id, validate_relative_path,
};
use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use tar::{Builder, EntryType, Header};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use url::Url;

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn build_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut tar = Builder::new(&mut gz);
        for (name, content) in entries {
            let mut header = Header::new_gnu();
            header.set_entry_type(EntryType::Regular);
            header.set_size(content.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, Cursor::new(content))
                .expect("append tar entry");
        }
        tar.finish().expect("finish tar");
    }
    gz.finish().expect("finish gz")
}

fn build_raw_tar_gz_with_path(raw_name: &[u8], entry_type: EntryType, payload: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    let mut header = [0u8; 512];
    let name_len = raw_name.len().min(100);
    header[..name_len].copy_from_slice(&raw_name[..name_len]);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_oct = format!("{:011o}\0", payload.len());
    header[124..136].copy_from_slice(size_oct.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        ");
    header[156] = entry_type.as_byte();
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let cksum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    let cksum_str = format!("{cksum:06o}\0 ");
    header[148..156].copy_from_slice(cksum_str.as_bytes());

    gz.write_all(&header).expect("write raw header");
    if !payload.is_empty() {
        gz.write_all(payload).expect("write payload");
        let pad = (512 - (payload.len() % 512)) % 512;
        if pad > 0 {
            gz.write_all(&vec![0u8; pad]).expect("write pad");
        }
    }
    gz.write_all(&[0u8; 1024]).expect("write tar eof");
    gz.finish().expect("finish gz")
}

async fn start_server(router: Router) -> (Url, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (Url::parse(&format!("http://{addr}")).expect("url"), handle)
}

fn sample_file_entry(url: &str, data: &[u8]) -> AssetManifestEntry {
    AssetManifestEntry {
        id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
        version: "1.0.0".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: url.to_owned(),
        sha256: sha256_hex(data),
        size_bytes: data.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    }
}

#[test]
fn manifest_validation_matrix() {
    let valid_sha = "A".repeat(64);
    let base = Url::parse("https://assets.example.com/v1/manifest.json").expect("base");

    // Valid manifest with relative URL and uppercase SHA-256 gets normalized.
    let mut valid = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: Some("2027-01-01T00:00:00Z".to_owned()),
        assets: vec![AssetManifestEntry {
            id: "semantic-tone-285d".to_owned(),
            version: "2027.01".to_owned(),
            format_version: 1,
            format: AssetFormat::File,
            url: "models/student.bin".to_owned(),
            sha256: valid_sha.clone(),
            size_bytes: 128,
            entry_filename: Some("student.bin".to_owned()),
            required_files: vec!["student.bin".to_owned()],
            policy: DownloadPolicy::OnDemand,
        }],
    };
    valid
        .validate(Some(&base), 1024 * 1024, false)
        .expect("valid manifest");
    assert_eq!(valid.assets[0].sha256, "a".repeat(64));

    // Bad schema version.
    let mut bad_schema = valid.clone();
    bad_schema.schema_version = 99;
    assert!(matches!(
        bad_schema.validate(Some(&base), 1024, false),
        Err(AssetStoreError::InvalidManifest { .. })
    ));

    // Duplicate ID.
    let mut dup = valid.clone();
    dup.assets.push(valid.assets[0].clone());
    assert!(matches!(
        dup.validate(Some(&base), 1024, false),
        Err(AssetStoreError::InvalidManifest { .. })
    ));

    // Invalid IDs.
    for bad_id in ["", "../a", "a..b", "A", "a/b", "a b", &("a".repeat(65))] {
        assert!(
            validate_asset_id(bad_id).is_err(),
            "expected error for {bad_id:?}"
        );
    }

    // Bad SHA-256.
    let mut bad_sha = valid.clone();
    bad_sha.assets[0].sha256 = "not-a-sha".to_owned();
    assert!(bad_sha.validate(Some(&base), 1024, false).is_err());

    // Size == 0.
    let mut zero_size = valid.clone();
    zero_size.assets[0].size_bytes = 0;
    assert!(zero_size.validate(Some(&base), 1024, false).is_err());

    // Non-loopback plain http:// rejected by default.
    let mut insecure = valid.clone();
    insecure.assets[0].url = "http://cdn.example.com/student.bin".to_owned();
    assert!(matches!(
        insecure.validate(Some(&base), 1024, false),
        Err(AssetStoreError::InvalidUrl { .. })
    ));
    // Allowed when explicitly enabled.
    insecure
        .validate(Some(&base), 1024, true)
        .expect("insecure allowed explicitly");

    // Loopback plain http:// allowed.
    for loopback in [
        "http://localhost:8080/a.bin",
        "http://127.0.0.1:8080/a.bin",
        "http://[::1]:8080/a.bin",
    ] {
        let mut loop_manifest = valid.clone();
        loop_manifest.assets[0].url = loopback.to_owned();
        loop_manifest
            .validate(Some(&base), 1024, false)
            .expect("loopback http allowed");
    }

    // Invalid entry_filename / required_files.
    for bad_path in [
        "",
        "../evil",
        "/etc/passwd",
        "C:evil",
        "a\\b",
        "a/./b",
        "a/../b",
        "a\0b",
        "a/",
    ] {
        assert!(
            validate_relative_path(bad_path).is_err(),
            "expected path error for {bad_path:?}"
        );
    }
}

#[tokio::test]
async fn single_file_download_and_cache_hit() {
    #[derive(Clone)]
    struct AppState {
        payload: Vec<u8>,
        manifest_json: String,
        asset_hits: Arc<AtomicUsize>,
    }

    let payload = b"hello-rune-asset-payload-0123456789".to_vec();
    let manifest_hits = Arc::new(AtomicUsize::new(0));
    let asset_hits = Arc::new(AtomicUsize::new(0));

    let manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![sample_file_entry("assets/model.bin", &payload)],
    };
    let manifest_json = serde_json::to_string(&manifest).expect("manifest json");
    let state = AppState {
        payload: payload.clone(),
        manifest_json,
        asset_hits: Arc::clone(&asset_hits),
    };
    let manifest_hits_clone = Arc::clone(&manifest_hits);

    let router = Router::new()
        .route(
            "/manifest.json",
            get(move |State(s): State<AppState>| {
                let mh = Arc::clone(&manifest_hits_clone);
                async move {
                    mh.fetch_add(1, Ordering::SeqCst);
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        s.manifest_json,
                    )
                }
            }),
        )
        .route(
            "/assets/model.bin",
            get(|State(s): State<AppState>| async move {
                s.asset_hits.fetch_add(1, Ordering::SeqCst);
                s.payload
            }),
        )
        .with_state(state);

    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("tempdir");
    let store = AssetStore::new(
        AssetStoreConfig::new(dir.path().to_path_buf())
            .with_manifest_url(Some(base.join("manifest.json").expect("manifest url"))),
    )
    .expect("store");

    let installed = store
        .ensure_asset(ASSET_ID_SEMANTIC_TONE_285D)
        .await
        .expect("first ensure");
    assert_eq!(asset_hits.load(Ordering::SeqCst), 1);
    assert_eq!(manifest_hits.load(Ordering::SeqCst), 1);
    assert!(
        installed
            .dir_path()
            .starts_with(dir.path().join("blobs").join(ASSET_ID_SEMANTIC_TONE_285D))
    );
    assert_eq!(
        std::fs::read(installed.entry_path().expect("entry path")).expect("read"),
        payload
    );

    // Second call hits cached manifest and local blob with 0 HTTP requests.
    let cached = store
        .ensure_asset(ASSET_ID_SEMANTIC_TONE_285D)
        .await
        .expect("second ensure");
    assert_eq!(cached.dir_path(), installed.dir_path());
    assert_eq!(asset_hits.load(Ordering::SeqCst), 1);
    assert_eq!(manifest_hits.load(Ordering::SeqCst), 1);

    // Remove asset cleans index and disk.
    assert!(
        store
            .remove_asset(ASSET_ID_SEMANTIC_TONE_285D)
            .expect("remove")
    );
    assert!(store.installed_asset(ASSET_ID_SEMANTIC_TONE_285D).is_none());
    assert!(!installed.dir_path().exists());
    assert!(
        !store
            .remove_asset(ASSET_ID_SEMANTIC_TONE_285D)
            .expect("second remove")
    );

    server.abort();
}

#[tokio::test]
async fn range_resume_200_ignore_416_and_stale_meta() {
    #[derive(Clone)]
    struct RangeState {
        payload: Vec<u8>,
        first_drop: Arc<AtomicBool>,
        saw_range: Arc<AtomicUsize>,
        mode: Arc<AtomicUsize>, // 0 = drop half then 206, 1 = ignore range return 200, 2 = return 416 once
        returned_416: Arc<AtomicBool>,
    }

    let payload: Vec<u8> = (0u8..=255).cycle().take(4096).collect();
    let state = RangeState {
        payload: payload.clone(),
        first_drop: Arc::new(AtomicBool::new(true)),
        saw_range: Arc::new(AtomicUsize::new(0)),
        mode: Arc::new(AtomicUsize::new(0)),
        returned_416: Arc::new(AtomicBool::new(false)),
    };

    let router = Router::new()
        .route(
            "/file.bin",
            get(
                |State(s): State<RangeState>, headers: HeaderMap| async move {
                    let mode = s.mode.load(Ordering::SeqCst);
                    let range_hdr = headers
                        .get(header::RANGE)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    if range_hdr.is_some() {
                        s.saw_range.fetch_add(1, Ordering::SeqCst);
                    }

                    if mode == 0 {
                        if s.first_drop.swap(false, Ordering::SeqCst) {
                            let partial = s.payload[..1024].to_vec();
                            let stream = futures_util::stream::unfold(0u8, move |step| {
                                let partial = partial.clone();
                                async move {
                                    match step {
                                        0 => Some((Ok::<_, std::io::Error>(partial), 1)),
                                        1 => {
                                            tokio::time::sleep(Duration::from_millis(25)).await;
                                            Some((
                                                Err(std::io::Error::other("simulated disconnect")),
                                                2,
                                            ))
                                        }
                                        _ => None,
                                    }
                                }
                            });
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_LENGTH, s.payload.len())
                                .body(Body::from_stream(stream))
                                .expect("response");
                        }
                        let start = range_hdr
                            .as_deref()
                            .and_then(|r| r.strip_prefix("bytes="))
                            .and_then(|r| r.strip_suffix('-'))
                            .and_then(|n| n.parse::<usize>().ok())
                            .expect("range header");
                        assert_eq!(start, 1024);
                        let rest = s.payload[start..].to_vec();
                        let end = s.payload.len() - 1;
                        return Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(
                                header::CONTENT_RANGE,
                                format!("bytes {start}-{end}/{}", s.payload.len()),
                            )
                            .header(header::CONTENT_LENGTH, rest.len())
                            .body(Body::from(rest))
                            .expect("206 response");
                    }

                    if mode == 1 {
                        // Ignore Range and return full 200.
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_LENGTH, s.payload.len())
                            .body(Body::from(s.payload.clone()))
                            .expect("200 response");
                    }

                    // Mode 2: return 416 once when Range is sent, then 200.
                    if range_hdr.is_some() && !s.returned_416.swap(true, Ordering::SeqCst) {
                        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                    }
                    s.payload.clone().into_response()
                },
            ),
        )
        .with_state(state.clone());

    let (base, server) = start_server(router).await;
    let url = base.join("file.bin").expect("url");
    let entry = sample_file_entry(url.as_str(), &payload);

    // 1. Mid-stream disconnect -> 206 resume.
    {
        let dir = TempDir::new().expect("dir");
        let store =
            AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
        assert!(store.ensure_entry(&entry, None).await.is_err());
        let part = dir
            .path()
            .join("staging")
            .join(&entry.id)
            .join(format!("{}.part", entry.sha256));
        assert_eq!(std::fs::metadata(&part).expect("part meta").len(), 1024);

        let installed = store.ensure_entry(&entry, None).await.expect("resume ok");
        assert_eq!(state.saw_range.load(Ordering::SeqCst), 1);
        assert_eq!(
            std::fs::read(installed.entry_path().expect("entry")).expect("read"),
            payload
        );
    }

    // 2. Server ignores Range and returns 200 OK (must truncate, not double-append).
    state.mode.store(1, Ordering::SeqCst);
    {
        let dir = TempDir::new().expect("dir");
        let staging = dir.path().join("staging").join(&entry.id);
        std::fs::create_dir_all(&staging).expect("staging");
        let part = staging.join(format!("{}.part", entry.sha256));
        let meta = staging.join(format!("{}.part.meta", entry.sha256));
        std::fs::write(&part, &payload[..512]).expect("write part");
        std::fs::write(
            &meta,
            serde_json::json!({
                "sha256": entry.sha256,
                "size_bytes": entry.size_bytes,
                "url": url.as_str(),
            })
            .to_string(),
        )
        .expect("write meta");

        let store =
            AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
        let installed = store.ensure_entry(&entry, None).await.expect("200 restart");
        assert_eq!(
            std::fs::read(installed.entry_path().expect("entry")).expect("read"),
            payload
        );
    }

    // 3. Server returns 416 -> auto clear .part and retry cleanly.
    state.mode.store(2, Ordering::SeqCst);
    {
        let dir = TempDir::new().expect("dir");
        let staging = dir.path().join("staging").join(&entry.id);
        std::fs::create_dir_all(&staging).expect("staging");
        let part = staging.join(format!("{}.part", entry.sha256));
        let meta = staging.join(format!("{}.part.meta", entry.sha256));
        std::fs::write(&part, &payload[..512]).expect("write part");
        std::fs::write(
            &meta,
            serde_json::json!({
                "sha256": entry.sha256,
                "size_bytes": entry.size_bytes,
                "url": url.as_str(),
            })
            .to_string(),
        )
        .expect("write meta");

        let store =
            AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
        let installed = store.ensure_entry(&entry, None).await.expect("416 retry");
        assert!(state.returned_416.load(Ordering::SeqCst));
        assert_eq!(
            std::fs::read(installed.entry_path().expect("entry")).expect("read"),
            payload
        );
    }

    // 4. Stale .part.meta with mismatched SHA-256 -> discarded without sending Range.
    let before_range_count = state.saw_range.load(Ordering::SeqCst);
    {
        let dir = TempDir::new().expect("dir");
        let staging = dir.path().join("staging").join(&entry.id);
        std::fs::create_dir_all(&staging).expect("staging");
        let part = staging.join(format!("{}.part", entry.sha256));
        let meta = staging.join(format!("{}.part.meta", entry.sha256));
        std::fs::write(&part, b"stale-junk").expect("write stale part");
        std::fs::write(
            &meta,
            serde_json::json!({
                "sha256": "0".repeat(64),
                "size_bytes": entry.size_bytes,
                "url": url.as_str(),
            })
            .to_string(),
        )
        .expect("write stale meta");

        let store =
            AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
        let installed = store
            .ensure_entry(&entry, None)
            .await
            .expect("fresh download");
        assert_eq!(state.saw_range.load(Ordering::SeqCst), before_range_count);
        assert_eq!(
            std::fs::read(installed.entry_path().expect("entry")).expect("read"),
            payload
        );
    }

    server.abort();
}

#[tokio::test]
async fn corrupt_upgrade_rolls_back_and_oversized_stream_aborts() {
    let v1 = b"version-1-good-bytes".to_vec();
    let v2_expected = b"version-2-good-bytes".to_vec();
    let v2_corrupt = b"version-2-CORRUPTED!".to_vec();
    let oversized = vec![42u8; 2048];

    let v1_clone = v1.clone();
    let router = Router::new()
        .route("/v1.bin", get(move || async move { v1_clone }))
        .route("/v2.bin", get(move || async move { v2_corrupt }))
        .route("/big.bin", get(move || async move { oversized }));

    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");

    let e1 = sample_file_entry(base.join("v1.bin").expect("v1").as_str(), &v1);
    let installed_v1 = store.ensure_entry(&e1, None).await.expect("install v1");

    // Corrupt v2 must fail checksum and keep v1 intact.
    let mut e2 = sample_file_entry(base.join("v2.bin").expect("v2").as_str(), &v2_expected);
    e2.version = "2.0.0".to_owned();
    let err = store
        .ensure_entry(&e2, None)
        .await
        .expect_err("corrupt v2 must fail");
    assert!(matches!(err, AssetStoreError::ChecksumMismatch { .. }));
    let part = dir
        .path()
        .join("staging")
        .join(&e2.id)
        .join(format!("{}.part", e2.sha256));
    assert!(!part.exists(), "corrupt .part must be removed");
    let still_v1 = store
        .installed_asset(ASSET_ID_SEMANTIC_TONE_285D)
        .expect("v1 must survive");
    assert_eq!(still_v1.sha256, installed_v1.sha256);
    assert_eq!(
        std::fs::read(still_v1.entry_path().expect("entry")).expect("read v1"),
        v1
    );

    // Oversized stream must abort with PayloadTooLarge.
    let mut e_big = sample_file_entry(base.join("big.bin").expect("big").as_str(), b"tiny");
    e_big.id = "big-test".to_owned();
    e_big.size_bytes = 64;
    let err = store
        .ensure_entry(&e_big, None)
        .await
        .expect_err("oversized must abort");
    assert!(matches!(err, AssetStoreError::PayloadTooLarge { .. }));

    server.abort();
}

#[tokio::test]
async fn tar_gz_extraction_and_security_rejections() {
    let valid_tar = build_tar_gz(&[
        ("dict/char.bin", b"char-data"),
        ("dict/sys.dic", b"dic-data"),
    ]);
    let zip_slip_tar = build_raw_tar_gz_with_path(b"../evil.txt", EntryType::Regular, b"owned");
    let symlink_tar = build_raw_tar_gz_with_path(b"dict/link", EntryType::Symlink, b"");
    let bomb_tar = build_tar_gz(&[("huge.bin", &vec![7u8; 4096])]);

    let valid_c = valid_tar.clone();
    let slip_c = zip_slip_tar.clone();
    let sym_c = symlink_tar.clone();
    let bomb_c = bomb_tar.clone();

    let router = Router::new()
        .route("/valid.tar.gz", get(move || async move { valid_c }))
        .route("/slip.tar.gz", get(move || async move { slip_c }))
        .route("/symlink.tar.gz", get(move || async move { sym_c }))
        .route("/bomb.tar.gz", get(move || async move { bomb_c }));

    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(
        AssetStoreConfig::new(dir.path().to_path_buf()).with_max_extracted_bytes(1024),
    )
    .expect("store");

    let make_tar_entry = |id: &str, url: &str, bytes: &[u8], req: Vec<&str>| AssetManifestEntry {
        id: id.to_owned(),
        version: "1".to_owned(),
        format_version: 1,
        format: AssetFormat::TarGz,
        url: url.to_owned(),
        sha256: sha256_hex(bytes),
        size_bytes: bytes.len() as u64,
        entry_filename: None,
        required_files: req.into_iter().map(str::to_owned).collect(),
        policy: DownloadPolicy::OnDemand,
    };

    // Valid tar.gz.
    let ok_entry = make_tar_entry(
        "ipadic",
        base.join("valid.tar.gz").expect("u").as_str(),
        &valid_tar,
        vec!["dict/char.bin", "dict/sys.dic"],
    );
    let installed = store
        .ensure_entry(&ok_entry, None)
        .await
        .expect("valid tar");
    assert_eq!(
        std::fs::read(installed.dir_path().join("dict/sys.dic")).expect("sys.dic"),
        b"dic-data"
    );

    // Missing required file.
    let missing_entry = make_tar_entry(
        "missing-req",
        base.join("valid.tar.gz").expect("u").as_str(),
        &valid_tar,
        vec!["dict/does-not-exist.bin"],
    );
    assert!(matches!(
        store.ensure_entry(&missing_entry, None).await,
        Err(AssetStoreError::MissingRequiredFile { .. })
    ));

    // Zip-Slip rejected.
    let slip_entry = make_tar_entry(
        "slip",
        base.join("slip.tar.gz").expect("u").as_str(),
        &zip_slip_tar,
        vec![],
    );
    assert!(matches!(
        store.ensure_entry(&slip_entry, None).await,
        Err(AssetStoreError::UnsafeArchive { .. })
    ));

    // Symlink rejected.
    let sym_entry = make_tar_entry(
        "symlink",
        base.join("symlink.tar.gz").expect("u").as_str(),
        &symlink_tar,
        vec![],
    );
    assert!(matches!(
        store.ensure_entry(&sym_entry, None).await,
        Err(AssetStoreError::UnsafeArchive { .. })
    ));

    // Bomb exceeding max_extracted_bytes rejected.
    let bomb_entry = make_tar_entry(
        "bomb",
        base.join("bomb.tar.gz").expect("u").as_str(),
        &bomb_tar,
        vec!["huge.bin"],
    );
    assert!(matches!(
        store.ensure_entry(&bomb_entry, None).await,
        Err(AssetStoreError::ArchiveTooLarge { .. })
    ));

    server.abort();
}

#[tokio::test]
async fn single_flight_progress_and_cancellation() {
    let payload: Vec<u8> = (0u8..=250).cycle().take(16_384).collect();
    let hits = Arc::new(AtomicUsize::new(0));
    let payload_c = payload.clone();
    let hits_c = Arc::clone(&hits);

    let router = Router::new().route(
        "/slow.bin",
        get(move || {
            let p = payload_c.clone();
            let h = Arc::clone(&hits_c);
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                let chunks: Vec<Result<Vec<u8>, std::io::Error>> =
                    p.chunks(4096).map(|c| Ok(c.to_vec())).collect();
                let stream = futures_util::stream::unfold(chunks.into_iter(), |mut iter| async {
                    let next = iter.next()?;
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    Some((next, iter))
                });
                let mut headers = HeaderMap::new();
                headers.insert(
                    header::CONTENT_LENGTH,
                    HeaderValue::from_str(&p.len().to_string()).expect("cl"),
                );
                (StatusCode::OK, headers, Body::from_stream(stream))
            }
        }),
    );

    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store =
        Arc::new(AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store"));
    let mut rx = store.subscribe_progress();
    let entry = sample_file_entry(base.join("slow.bin").expect("u").as_str(), &payload);

    let mut handles = Vec::new();
    for _ in 0..5 {
        let s = Arc::clone(&store);
        let e = entry.clone();
        handles.push(tokio::spawn(async move { s.ensure_entry(&e, None).await }));
    }
    let mut results = Vec::new();
    for h in handles {
        results.push(h.await.expect("join").expect("ensure"));
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "must coalesce 5 callers to 1 download"
    );
    let expected_sha = results[0].sha256.clone();
    for r in &results {
        assert_eq!(r.sha256, expected_sha);
    }

    // Verify monotonic progress ending in Completed.
    let mut seen_bytes = Vec::new();
    let mut saw_completed = false;
    while let Ok(ev) = rx.try_recv() {
        if ev.asset_id == entry.id {
            seen_bytes.push(ev.bytes_downloaded);
            if ev.phase == DownloadPhase::Completed {
                saw_completed = true;
            }
        }
    }
    assert!(saw_completed, "expected Completed progress event");
    for w in seen_bytes.windows(2) {
        assert!(w[0] <= w[1], "bytes must be monotonic: {seen_bytes:?}");
    }

    // Cancel an upgrade without harming the installed version.
    let mut entry_v2 = entry.clone();
    entry_v2.version = "2.0.0".to_owned();
    let store_c = Arc::clone(&store);
    let e2_c = entry_v2.clone();
    let dl = tokio::spawn(async move { store_c.ensure_entry(&e2_c, None).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(store.cancel_download(&entry_v2.id));
    let cancel_err = dl.await.expect("join").expect_err("expected cancelled");
    assert!(matches!(cancel_err, AssetStoreError::Cancelled { .. }));
    assert!(store.installed_asset(&entry.id).is_some());

    server.abort();
}

#[tokio::test]
async fn pluggable_transport_materialized_dir() {
    struct MockBackgroundAssetsTransport {
        ext_dir: std::path::PathBuf,
    }

    #[async_trait]
    impl AssetTransport for MockBackgroundAssetsTransport {
        async fn fetch_manifest(
            &self,
            _manifest_url: &Url,
        ) -> Result<AssetManifest, AssetStoreError> {
            Err(AssetStoreError::ManifestNotConfigured)
        }

        async fn fetch_asset(
            &self,
            _entry: &AssetManifestEntry,
            _resolved_url: &Url,
            _dest: &TransportDestination,
            _progress: ProgressSink,
            _cancel: CancellationToken,
        ) -> Result<TransportOutcome, AssetStoreError> {
            Ok(TransportOutcome::MaterializedDir {
                path: self.ext_dir.clone(),
            })
        }
    }

    let store_dir = TempDir::new().expect("store dir");
    let ext_dir = TempDir::new().expect("ext dir");
    let file_path = ext_dir.path().join("model.bin");
    let data = b"apple-ba-materialized";
    std::fs::write(&file_path, data).expect("write ext file");

    let store = AssetStore::with_transport(
        AssetStoreConfig::new(store_dir.path().to_path_buf()),
        Arc::new(MockBackgroundAssetsTransport {
            ext_dir: ext_dir.path().to_path_buf(),
        }),
    )
    .expect("store");

    let entry = sample_file_entry("https://apple.example.com/model.bin", data);
    let installed = store
        .ensure_entry(&entry, None)
        .await
        .expect("materialized");
    assert_eq!(installed.dir_path(), ext_dir.path());
    assert_eq!(installed.entry_path(), Some(file_path.clone()));

    // Removing from index must never delete an externally managed directory.
    assert!(store.remove_asset(&entry.id).expect("remove"));
    assert!(file_path.exists());
}

#[tokio::test]
async fn set_manifest_url_validates_and_clears_stale_cache() {
    let payload = b"manifest-url-update-test".to_vec();
    let manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![sample_file_entry("assets/model.bin", &payload)],
    };
    let manifest_json = serde_json::to_string(&manifest).expect("manifest json");
    let router = Router::new().route(
        "/manifest.json",
        get(move || async move { ([(header::CONTENT_TYPE, "application/json")], manifest_json) }),
    );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    assert!(store.manifest_url().is_none());

    // Reject insecure non-loopback plain HTTP.
    let bad_url = Url::parse("http://example.com/manifest.json").expect("bad url");
    assert!(matches!(
        store.set_manifest_url(Some(bad_url)),
        Err(AssetStoreError::InvalidUrl { .. })
    ));

    // Set valid loopback URL and fetch manifest into cache.
    let good_url = base.join("manifest.json").expect("good url");
    store
        .set_manifest_url(Some(good_url.clone()))
        .expect("set good url");
    assert_eq!(store.manifest_url(), Some(good_url));
    store.refresh_manifest().await.expect("refresh manifest");
    assert!(store.cached_manifest().is_some());

    // Clearing manifest URL removes stale cache and restores offline mode.
    store.set_manifest_url(None).expect("clear url");
    assert!(store.manifest_url().is_none());
    assert!(store.cached_manifest().is_none());
    assert!(matches!(
        store.refresh_manifest().await,
        Err(AssetStoreError::ManifestNotConfigured)
    ));

    server.abort();
}

#[test]
fn windows_relative_path_validation_matrix() {
    for bad in [
        "a/C:evil",
        "a/foo:ads",
        "a/CON.txt",
        "a/nul",
        "a/com1.bin",
        "a/lpt9",
        "a/foo.",
        "a/foo ",
    ] {
        assert!(
            validate_relative_path(bad).is_err(),
            "expected Windows safety rejection for {bad:?}"
        );
    }
    assert!(validate_relative_path("dict/sys.dic").is_ok());
}

#[tokio::test]
async fn same_sha_renamed_entry_uses_separate_layout_dir_and_keeps_old_on_validation_failure() {
    let payload = b"shared-bytes-different-filenames".to_vec();
    let payload_c = payload.clone();
    let router = Router::new().route("/data.bin", get(move || async move { payload_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let mut rx = store.subscribe_progress();

    let mut v1 = sample_file_entry(base.join("data.bin").expect("u").as_str(), &payload);
    v1.entry_filename = Some("a.bin".to_owned());
    v1.required_files = vec!["a.bin".to_owned()];
    let installed_v1 = store.ensure_entry(&v1, None).await.expect("install v1");
    assert!(installed_v1.dir_path().join("a.bin").is_file());

    // Drain v1 progress events.
    while rx.try_recv().is_ok() {}

    // v2 has identical SHA but different filename; fail pre-commit validation -> v1 survives and
    // no Completed event is emitted.
    let mut v2 = v1.clone();
    v2.version = "2.0.0".to_owned();
    v2.entry_filename = Some("b.bin".to_owned());
    v2.required_files = vec!["b.bin".to_owned()];
    let reject = Arc::new(|_dir: &std::path::Path, _e: &AssetManifestEntry| {
        Err("incompatible format".to_owned())
    });
    let err = store
        .ensure_entry_with_validator(&v2, None, Some(reject))
        .await
        .expect_err("validator must reject");
    assert!(matches!(err, AssetStoreError::ValidationFailed { .. }));
    let mut saw_completed = false;
    while let Ok(ev) = rx.try_recv() {
        if ev.phase == DownloadPhase::Completed {
            saw_completed = true;
        }
    }
    assert!(!saw_completed, "failed validation must not emit Completed");
    let still_v1 = store
        .installed_asset(&v1.id)
        .expect("v1 must remain installed");
    assert_eq!(still_v1.entry_filename.as_deref(), Some("a.bin"));
    assert!(still_v1.dir_path().join("a.bin").is_file());

    // Now accept v2: must install into a separate layout-hashed directory.
    let installed_v2 = store.ensure_entry(&v2, None).await.expect("install v2");
    assert_ne!(installed_v2.dir_rel_path, installed_v1.dir_rel_path);
    assert!(installed_v2.dir_path().join("b.bin").is_file());
    assert!(
        !installed_v1.dir_path().exists(),
        "old dir recycled after commit"
    );

    server.abort();
}

#[tokio::test]
async fn stale_refresh_does_not_overwrite_new_source_cache() {
    let payload = b"catalog-a-bytes".to_vec();
    let m_a = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![sample_file_entry(
            "https://a.example.com/model.bin",
            &payload,
        )],
    };
    let m_a_json = serde_json::to_string(&m_a).expect("json");
    let router = Router::new().route(
        "/slow-a.json",
        get(move || async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            ([(header::CONTENT_TYPE, "application/json")], m_a_json)
        }),
    );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = Arc::new(
        AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf())
                .with_manifest_url(Some(base.join("slow-a.json").expect("u"))),
        )
        .expect("store"),
    );

    let s_bg = Arc::clone(&store);
    let refresh_task = tokio::spawn(async move { s_bg.refresh_manifest().await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    // Switch to offline while A is in flight.
    store.set_manifest_url(None).expect("clear url");
    let err = refresh_task
        .await
        .expect("join")
        .expect_err("stale refresh must abort");
    assert!(matches!(err, AssetStoreError::Cancelled { .. }));
    assert!(store.cached_manifest().is_none());

    server.abort();
}

#[tokio::test]
async fn archive_rejects_excess_directories_and_oversized_gnu_longname() {
    // 1. Directory count bomb.
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut tar = Builder::new(&mut gz);
        for i in 0..5 {
            let mut h = Header::new_gnu();
            h.set_entry_type(EntryType::Directory);
            h.set_size(0);
            h.set_mode(0o755);
            h.set_cksum();
            tar.append_data(&mut h, format!("d{i}/"), Cursor::new([] as [u8; 0]))
                .expect("append dir");
        }
        tar.finish().expect("finish tar");
    }
    let dir_bomb = gz.finish().expect("finish gz");

    let dir = TempDir::new().expect("dir");
    let bomb_path = dir.path().join("dirs.tar.gz");
    std::fs::write(&bomb_path, &dir_bomb).expect("write bomb");
    let err = asset_store::extract_tar_gz_safely(
        &bomb_path,
        &dir.path().join("out-dirs"),
        asset_store::ArchiveLimits {
            max_extracted_bytes: 1024 * 1024,
            max_files: 3,
        },
    )
    .expect_err("dir count must be enforced");
    assert!(matches!(err, AssetStoreError::ArchiveTooLarge { .. }));

    // 2. Oversized GNU LongName extension header bomb.
    let long_name = vec![b'a'; 20_000];
    let long_tar = build_raw_tar_gz_with_path(b"././@LongLink", EntryType::GNULongName, &long_name);
    let long_path = dir.path().join("longname.tar.gz");
    std::fs::write(&long_path, &long_tar).expect("write long");
    let err = asset_store::extract_tar_gz_safely(
        &long_path,
        &dir.path().join("out-long"),
        asset_store::ArchiveLimits {
            max_extracted_bytes: 1024,
            max_files: 1,
        },
    )
    .expect_err("oversized LongName must be rejected");
    assert!(matches!(err, AssetStoreError::ArchiveTooLarge { .. }));
}

#[tokio::test]
async fn remove_does_not_touch_prefix_sibling_staging_and_invalid_206_retries() {
    let payload: Vec<u8> = (0u8..=255).cycle().take(2048).collect();
    let saw_206 = Arc::new(AtomicBool::new(false));
    let payload_c = payload.clone();
    let saw_206_c = Arc::clone(&saw_206);
    let router = Router::new().route(
        "/bad206.bin",
        get(move |headers: HeaderMap| {
            let p = payload_c.clone();
            let flag = Arc::clone(&saw_206_c);
            async move {
                if headers.get(header::RANGE).is_some() && !flag.swap(true, Ordering::SeqCst) {
                    // Return malformed 206 missing Content-Range.
                    return Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .body(Body::from(b"junk".to_vec()))
                        .expect("resp");
                }
                p.into_response()
            }
        }),
    );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");

    // Seed sibling staging file for `model-v2` and remove `model`.
    let sibling_dir = dir.path().join("staging").join("model-v2");
    std::fs::create_dir_all(&sibling_dir).expect("mkdir sibling");
    let sibling_part = sibling_dir.join("abc.part");
    std::fs::write(&sibling_part, b"keep-me").expect("write sibling");
    assert!(!store.remove_asset("model").expect("remove nonexistent"));
    assert!(sibling_part.exists(), "must not delete model-v2 staging");

    // Seed valid resume meta so client sends Range and receives malformed 206 -> auto retry from 0.
    let url = base.join("bad206.bin").expect("url");
    let mut entry = sample_file_entry(url.as_str(), &payload);
    entry.id = "bad206".to_owned();
    let staging = dir.path().join("staging").join(&entry.id);
    std::fs::create_dir_all(&staging).expect("staging");
    std::fs::write(
        staging.join(format!("{}.part", entry.sha256)),
        &payload[..256],
    )
    .expect("part");
    std::fs::write(
        staging.join(format!("{}.part.meta", entry.sha256)),
        serde_json::json!({
            "sha256": entry.sha256,
            "size_bytes": entry.size_bytes,
            "url": url.as_str(),
        })
        .to_string(),
    )
    .expect("meta");
    let installed = store
        .ensure_entry(&entry, None)
        .await
        .expect("retry succeeds");
    assert!(saw_206.load(Ordering::SeqCst));
    assert_eq!(
        std::fs::read(installed.entry_path().expect("entry")).expect("read"),
        payload
    );

    server.abort();
}

#[tokio::test]
async fn target_change_during_inflight_waits_and_installs_newer_target() {
    let v1 = b"first-version-bytes".to_vec();
    let v2 = b"second-version-bytes!".to_vec();
    let v1_c = v1.clone();
    let v2_c = v2.clone();
    let router = Router::new()
        .route(
            "/v1.bin",
            get(move || async move {
                tokio::time::sleep(Duration::from_millis(80)).await;
                v1_c
            }),
        )
        .route("/v2.bin", get(move || async move { v2_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store =
        Arc::new(AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store"));

    let e1 = sample_file_entry(base.join("v1.bin").expect("v1").as_str(), &v1);
    let mut e2 = sample_file_entry(base.join("v2.bin").expect("v2").as_str(), &v2);
    e2.version = "2.0.0".to_owned();

    let s1 = Arc::clone(&store);
    let e1_c = e1.clone();
    let t1 = tokio::spawn(async move { s1.ensure_entry(&e1_c, None).await });
    tokio::time::sleep(Duration::from_millis(15)).await;
    let res2 = store.ensure_entry(&e2, None).await.expect("install v2");
    let _ = t1.await.expect("join t1");
    assert_eq!(res2.version, "2.0.0");
    assert_eq!(res2.sha256, e2.sha256);
    assert_eq!(
        store.installed_asset(&e2.id).expect("installed").sha256,
        e2.sha256
    );

    server.abort();
}

#[tokio::test]
async fn cancel_during_validation_aborts_and_new_request_runs_fresh() {
    let payload = b"validate-cancel-bytes".to_vec();
    let p_c = payload.clone();
    let router = Router::new().route("/vc.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store =
        Arc::new(AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store"));
    let entry = sample_file_entry(base.join("vc.bin").expect("u").as_str(), &payload);

    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let entered_c = Arc::clone(&entered);
    let release_c = Arc::clone(&release);
    let validator: asset_store::AssetValidator = Arc::new(move |_dir, _e| {
        entered_c.notify_one();
        let rt = tokio::runtime::Handle::current();
        rt.block_on(release_c.notified());
        Ok(())
    });

    let s1 = Arc::clone(&store);
    let e1 = entry.clone();
    let t1 = tokio::spawn(async move {
        s1.ensure_entry_with_validator(&e1, None, Some(validator))
            .await
    });
    entered.notified().await;
    assert!(store.cancel_download(&entry.id));

    // Start a fresh request IMMEDIATELY after cancel — must NOT join the cancelled slot.
    let s2 = Arc::clone(&store);
    let e2 = entry.clone();
    let t2 = tokio::spawn(async move { s2.ensure_entry(&e2, None).await });
    release.notify_one();

    let err1 = t1.await.expect("join t1").expect_err("t1 must cancel");
    assert!(matches!(err1, AssetStoreError::Cancelled { .. }));
    let ok2 = t2.await.expect("join t2").expect("t2 must succeed cleanly");
    assert_eq!(ok2.sha256, entry.sha256);

    server.abort();
}

#[tokio::test]
async fn remove_asset_write_failure_rolls_back_memory_index() {
    let payload = b"keep-in-index-on-write-fail".to_vec();
    let p_c = payload.clone();
    let router = Router::new().route("/rm.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let entry = sample_file_entry(base.join("rm.bin").expect("u").as_str(), &payload);
    let installed = store.ensure_entry(&entry, None).await.expect("install");

    // Replace index.json with a directory so atomic persist fails.
    let index_path = dir.path().join("index.json");
    std::fs::remove_file(&index_path).expect("rm index");
    std::fs::create_dir(&index_path).expect("dir blocker");

    assert!(store.remove_asset(&entry.id).is_err());
    assert!(
        store.installed_asset(&entry.id).is_some(),
        "in-memory index must stay intact on write failure"
    );
    assert!(installed.dir_path().is_dir());

    server.abort();
}

#[tokio::test]
async fn reinstall_after_deleting_installed_file_uses_new_unique_dir() {
    let payload = b"unique-publish-dir-payload".to_vec();
    let p_c = payload.clone();
    let router = Router::new().route("/u.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let entry = sample_file_entry(base.join("u.bin").expect("u").as_str(), &payload);

    let first = store.ensure_entry(&entry, None).await.expect("first");
    let entry_path = first.entry_path().expect("entry path");
    std::fs::remove_file(&entry_path).expect("delete installed file");
    assert!(store.installed_asset(&entry.id).is_none());

    let second = store.ensure_entry(&entry, None).await.expect("reinstall");
    assert_ne!(first.dir_rel_path, second.dir_rel_path);
    assert!(second.entry_path().expect("entry2").is_file());
    assert_eq!(
        std::fs::read(second.entry_path().expect("entry2")).expect("read"),
        payload
    );

    server.abort();
}

#[tokio::test]
async fn failed_v2_activation_rolls_back_to_v1_without_touching_index_or_dir() {
    let v1_bytes = b"version-one-good-bytes".to_vec();
    let v2_bytes = b"version-two-bad-activation".to_vec();
    let v1_c = v1_bytes.clone();
    let v2_c = v2_bytes.clone();
    let router = Router::new()
        .route("/v1.bin", get(move || async move { v1_c }))
        .route("/v2.bin", get(move || async move { v2_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let mut rx = store.subscribe_progress();

    let e1 = sample_file_entry(base.join("v1.bin").expect("v1").as_str(), &v1_bytes);
    let installed_v1 = store.ensure_entry(&e1, None).await.expect("install v1");

    // Pre-seed a same-SHA same-length corrupted sibling directory under blobs/<id>/ to prove
    // unique immutable publishing never reuses pre-existing unvalidated directories.
    let v2_sha = sha256_hex(&v2_bytes);
    let decoy = dir
        .path()
        .join("blobs")
        .join(&e1.id)
        .join(format!("{v2_sha}-decoy"));
    std::fs::create_dir_all(&decoy).expect("mkdir decoy");
    std::fs::write(decoy.join("model.bin"), vec![0u8; v2_bytes.len()]).expect("write decoy");

    while rx.try_recv().is_ok() {}

    let mut e2 = sample_file_entry(base.join("v2.bin").expect("v2").as_str(), &v2_bytes);
    e2.version = "2.0.0".to_owned();
    let rolled_back_to = Arc::new(std::sync::Mutex::new(None::<Option<String>>));
    let rb_c = Arc::clone(&rolled_back_to);
    let hooks = asset_store::InstallHooks {
        validator: None,
        activator: Some(Arc::new(|_| Err("activation boom".to_owned()))),
        rollback: Some(Arc::new(move |prev| {
            *rb_c.lock().expect("lock") = Some(prev.map(|a| a.version.clone()));
        })),
    };
    let err = store
        .ensure_entry_with_hooks(&e2, None, hooks)
        .await
        .expect_err("activation must fail");
    assert!(matches!(err, AssetStoreError::ValidationFailed { .. }));

    let mut saw_completed = false;
    while let Ok(ev) = rx.try_recv() {
        if ev.phase == DownloadPhase::Completed {
            saw_completed = true;
        }
    }
    assert!(
        !saw_completed,
        "failed activation must never emit Completed"
    );
    assert_eq!(
        *rolled_back_to.lock().expect("lock"),
        Some(Some("1.0.0".to_owned())),
        "rollback must receive previous v1 asset"
    );

    let active = store.installed_asset(&e1.id).expect("v1 must survive");
    assert_eq!(active.version, "1.0.0");
    assert_eq!(active.dir_rel_path, installed_v1.dir_rel_path);
    assert_eq!(
        std::fs::read(active.entry_path().expect("v1 file")).expect("read v1"),
        v1_bytes
    );

    server.abort();
}

#[tokio::test]
async fn cancel_during_stale_failing_validator_lets_immediate_retry_succeed() {
    let payload = b"retry-after-stale-validator-err".to_vec();
    let p_c = payload.clone();
    let router = Router::new().route("/stale.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store =
        Arc::new(AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store"));
    let entry = sample_file_entry(base.join("stale.bin").expect("u").as_str(), &payload);

    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let entered_c = Arc::clone(&entered);
    let release_c = Arc::clone(&release);
    let validator: asset_store::AssetValidator = Arc::new(move |_dir, _e| {
        entered_c.notify_one();
        let rt = tokio::runtime::Handle::current();
        rt.block_on(release_c.notified());
        Err("stale".to_owned())
    });

    let s1 = Arc::clone(&store);
    let e1 = entry.clone();
    let t1 = tokio::spawn(async move {
        s1.ensure_entry_with_validator(&e1, None, Some(validator))
            .await
    });
    entered.notified().await;
    assert!(store.cancel_download(&entry.id));

    // Immediate retry must wait for the cancelled task's exit barrier rather than sharing its
    // .part files or inheriting its stale error.
    let s2 = Arc::clone(&store);
    let e2 = entry.clone();
    let t2 = tokio::spawn(async move { s2.ensure_entry(&e2, None).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    release.notify_one();

    let err1 = t1.await.expect("join t1").expect_err("t1 must cancel");
    assert!(matches!(err1, AssetStoreError::Cancelled { .. }));
    let ok2 = t2.await.expect("join t2").expect("t2 must succeed");
    assert_eq!(ok2.sha256, entry.sha256);

    server.abort();
}

#[tokio::test]
async fn same_sha_different_version_is_not_reused() {
    let payload = b"same-sha-version-bump".to_vec();
    let p_c = payload.clone();
    let router = Router::new().route("/ver.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");

    let v1 = sample_file_entry(base.join("ver.bin").expect("u").as_str(), &payload);
    let inst1 = store.ensure_entry(&v1, None).await.expect("install v1");

    let mut v2 = v1.clone();
    v2.version = "2.0.0".to_owned();
    assert!(!AssetStore::matches_manifest_entry(&inst1, &v2));

    let inst2 = store.ensure_entry(&v2, None).await.expect("install v2");
    assert_eq!(inst2.version, "2.0.0");
    assert_ne!(inst1.dir_rel_path, inst2.dir_rel_path);
    assert!(AssetStore::matches_manifest_entry(&inst2, &v2));

    server.abort();
}

#[tokio::test]
async fn http_206_rejects_oversized_body_and_continues_valid_short_subranges() {
    let payload: Vec<u8> = (0u8..100).collect();

    // 1. Oversized 206 body: Content-Range bytes 40-59/100 (20 bytes) with 60 bytes body.
    let router_bad = Router::new().route(
        "/over.bin",
        get(|| async move {
            Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, "bytes 40-59/100")
                .body(Body::from(vec![7u8; 60]))
                .expect("resp")
        }),
    );
    let (base_bad, server_bad) = start_server(router_bad).await;
    let dir_bad = TempDir::new().expect("dir");
    let store_bad =
        AssetStore::new(AssetStoreConfig::new(dir_bad.path().to_path_buf())).expect("store");
    let url_bad = base_bad.join("over.bin").expect("u");
    let mut entry_bad = sample_file_entry(url_bad.as_str(), &payload);
    entry_bad.id = "over206".to_owned();
    let st_bad = dir_bad.path().join("staging").join(&entry_bad.id);
    std::fs::create_dir_all(&st_bad).expect("mkdir");
    std::fs::write(
        st_bad.join(format!("{}.part", entry_bad.sha256)),
        &payload[..40],
    )
    .expect("part");
    std::fs::write(
        st_bad.join(format!("{}.part.meta", entry_bad.sha256)),
        serde_json::json!({
            "sha256": entry_bad.sha256,
            "size_bytes": entry_bad.size_bytes,
            "url": url_bad.as_str(),
        })
        .to_string(),
    )
    .expect("meta");
    let err = store_bad
        .ensure_entry(&entry_bad, None)
        .await
        .expect_err("oversized 206 body must fail");
    assert!(matches!(err, AssetStoreError::Transport { .. }));
    server_bad.abort();

    // 2. Valid two-segment short sub-range continuation: 40-69/100 then 70-99/100.
    let p_c = payload.clone();
    let router_sub = Router::new().route(
        "/sub.bin",
        get(move |headers: HeaderMap| {
            let p = p_c.clone();
            async move {
                let range = headers
                    .get(header::RANGE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if range == "bytes=40-" {
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(header::CONTENT_RANGE, "bytes 40-69/100")
                        .header(header::CONTENT_LENGTH, "30")
                        .body(Body::from(p[40..70].to_vec()))
                        .expect("resp1")
                } else if range == "bytes=70-" {
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(header::CONTENT_RANGE, "bytes 70-99/100")
                        .header(header::CONTENT_LENGTH, "30")
                        .body(Body::from(p[70..100].to_vec()))
                        .expect("resp2")
                } else {
                    Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .body(Body::empty())
                        .expect("bad")
                }
            }
        }),
    );
    let (base_sub, server_sub) = start_server(router_sub).await;
    let dir_sub = TempDir::new().expect("dir");
    let store_sub =
        AssetStore::new(AssetStoreConfig::new(dir_sub.path().to_path_buf())).expect("store");
    let url_sub = base_sub.join("sub.bin").expect("u");
    let mut entry_sub = sample_file_entry(url_sub.as_str(), &payload);
    entry_sub.id = "sub206".to_owned();
    let st_sub = dir_sub.path().join("staging").join(&entry_sub.id);
    std::fs::create_dir_all(&st_sub).expect("mkdir");
    std::fs::write(
        st_sub.join(format!("{}.part", entry_sub.sha256)),
        &payload[..40],
    )
    .expect("part");
    std::fs::write(
        st_sub.join(format!("{}.part.meta", entry_sub.sha256)),
        serde_json::json!({
            "sha256": entry_sub.sha256,
            "size_bytes": entry_sub.size_bytes,
            "url": url_sub.as_str(),
        })
        .to_string(),
    )
    .expect("meta");
    let installed = store_sub
        .ensure_entry(&entry_sub, None)
        .await
        .expect("short subrange continuation succeeds");
    assert_eq!(
        std::fs::read(installed.entry_path().expect("entry")).expect("read"),
        payload
    );
    server_sub.abort();
}

#[tokio::test]
async fn size_bytes_mismatch_not_reused_and_remove_preserves_sibling_blob_dir() {
    let payload = b"r3-size-and-remove-test".to_vec();
    let p_c = payload.clone();
    let router = Router::new().route("/r3.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let entry = sample_file_entry(base.join("r3.bin").expect("u").as_str(), &payload);
    let installed = store.ensure_entry(&entry, None).await.expect("install");

    // Same SHA/version but different size_bytes must NOT match.
    let mut different_size = entry.clone();
    different_size.size_bytes += 1;
    assert!(!AssetStore::matches_manifest_entry(
        &installed,
        &different_size
    ));

    // Seed a sibling version directory under blobs/<id>/; remove_asset must delete ONLY the
    // indexed asset's own directory and preserve the sibling directory intact.
    let sibling_dir = dir
        .path()
        .join("blobs")
        .join(&entry.id)
        .join("sibling-newer-version");
    std::fs::create_dir_all(&sibling_dir).expect("mkdir sibling");
    let sibling_file = sibling_dir.join("model.bin");
    std::fs::write(&sibling_file, b"keep-sibling").expect("write sibling");

    assert!(store.remove_asset(&entry.id).expect("remove"));
    assert!(!installed.dir_path().exists());
    assert!(
        sibling_file.is_file(),
        "remove_asset must never delete sibling blob directories"
    );
    server.abort();
}

#[tokio::test]
async fn shutdown_and_drain_waits_for_inflight_remove_and_rejects_new_writes() {
    let v1_bytes = b"r3-shutdown-drain-v1".to_vec();
    let v2_bytes = b"r3-shutdown-drain-v2".to_vec();
    let v1 = AssetManifestEntry {
        id: "drain-pack".to_owned(),
        version: "1".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "https://assets.example/v1.bin".to_owned(),
        sha256: sha256_hex(&v1_bytes),
        size_bytes: v1_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let v2 = AssetManifestEntry {
        id: "drain-pack".to_owned(),
        version: "2".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "https://assets.example/v2.bin".to_owned(),
        sha256: sha256_hex(&v2_bytes),
        size_bytes: v2_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };

    struct BlockingUpgradeTransport {
        v1_bytes: Vec<u8>,
        v2_started: Arc<tokio::sync::Notify>,
        v2_cancelled: Arc<tokio::sync::Notify>,
        v2_release: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl AssetTransport for BlockingUpgradeTransport {
        async fn fetch_manifest(&self, _url: &Url) -> Result<AssetManifest, AssetStoreError> {
            Err(AssetStoreError::ManifestNotConfigured)
        }

        async fn fetch_asset(
            &self,
            entry: &AssetManifestEntry,
            _resolved_url: &Url,
            dest: &TransportDestination,
            _progress: ProgressSink,
            cancel: CancellationToken,
        ) -> Result<TransportOutcome, AssetStoreError> {
            if entry.version == "1" {
                std::fs::write(&dest.part_path, &self.v1_bytes)?;
                return Ok(TransportOutcome::DownloadedFile {
                    path: dest.part_path.clone(),
                });
            }
            self.v2_started.notify_one();
            cancel.cancelled().await;
            self.v2_cancelled.notify_one();
            self.v2_release.notified().await;
            Err(AssetStoreError::Cancelled {
                id: entry.id.clone(),
            })
        }
    }

    let v2_started = Arc::new(tokio::sync::Notify::new());
    let v2_cancelled = Arc::new(tokio::sync::Notify::new());
    let v2_release = Arc::new(tokio::sync::Notify::new());
    let transport = Arc::new(BlockingUpgradeTransport {
        v1_bytes,
        v2_started: Arc::clone(&v2_started),
        v2_cancelled: Arc::clone(&v2_cancelled),
        v2_release: Arc::clone(&v2_release),
    });

    let dir = TempDir::new().expect("dir");
    let store = Arc::new(
        AssetStore::with_transport(AssetStoreConfig::new(dir.path().to_path_buf()), transport)
            .expect("store"),
    );
    store.ensure_entry(&v1, None).await.expect("install v1");

    // Start a blocking v2 upgrade so remove_asset_async is admitted and waits on v2's exit barrier.
    let s_up = Arc::clone(&store);
    let v2_for_task = v2.clone();
    let upgrade_task = tokio::spawn(async move { s_up.ensure_entry(&v2_for_task, None).await });
    v2_started.notified().await;

    let remove_store = Arc::clone(&store);
    let remove_id = v1.id.clone();
    let remove_task =
        tokio::spawn(async move { remove_store.remove_asset_async(&remove_id).await });
    // Removal cancels v2 only AFTER acquiring lifecycle_gate.read() (proving admission).
    v2_cancelled.notified().await;

    let shutdown_done = Arc::new(AtomicBool::new(false));
    let shutdown_done_c = Arc::clone(&shutdown_done);
    let s_sd = Arc::clone(&store);
    let shutdown_task = tokio::spawn(async move {
        s_sd.shutdown_and_drain().await;
        shutdown_done_c.store(true, Ordering::Release);
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !shutdown_done.load(Ordering::Acquire),
        "shutdown_and_drain must wait until the admitted removal exits"
    );

    v2_release.notify_one();
    shutdown_task.await.expect("join shutdown");
    assert!(matches!(
        upgrade_task.await.expect("join upgrade"),
        Err(AssetStoreError::Cancelled { .. })
    ));
    let removed = remove_task
        .await
        .expect("join remove")
        .expect("admitted remove must succeed");
    assert!(removed);
    assert!(store.installed_asset(&v1.id).is_none());

    // All subsequent mutating calls must be rejected after shutdown.
    assert!(matches!(
        store.set_manifest_url(None),
        Err(AssetStoreError::Cancelled { .. })
    ));
    assert!(matches!(
        store.remove_asset(&v1.id),
        Err(AssetStoreError::Cancelled { .. })
    ));
    assert!(matches!(
        store.ensure_entry(&v1, None).await,
        Err(AssetStoreError::Cancelled { .. })
    ));
    assert!(matches!(
        store.refresh_manifest().await,
        Err(AssetStoreError::Cancelled { .. })
    ));
}

#[tokio::test]
async fn ensure_asset_auto_fetches_manifest_and_records_uncompressed_disk_size() {
    let uncompressed = vec![b'A'; 64 * 1024];
    let archive = build_tar_gz(&[("payload.bin", &uncompressed)]);
    let archive_sha = sha256_hex(&archive);
    assert!(archive.len() < uncompressed.len());

    let manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![AssetManifestEntry {
            id: "auto-pack".to_owned(),
            version: "1".to_owned(),
            format_version: 1,
            format: AssetFormat::TarGz,
            url: "./auto-pack.tar.gz".to_owned(),
            sha256: archive_sha,
            size_bytes: archive.len() as u64,
            entry_filename: Some("payload.bin".to_owned()),
            required_files: vec!["payload.bin".to_owned()],
            policy: DownloadPolicy::OnDemand,
        }],
    };
    let manifest_json = serde_json::to_string(&manifest).expect("manifest json");
    let archive_c = archive.clone();
    let router =
        Router::new()
            .route(
                "/manifest.json",
                get(move || async move {
                    ([(header::CONTENT_TYPE, "application/json")], manifest_json)
                }),
            )
            .route("/auto-pack.tar.gz", get(move || async move { archive_c }));
    let (base, server) = start_server(router).await;

    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(
        AssetStoreConfig::new(dir.path().to_path_buf())
            .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
    )
    .expect("store");
    assert!(store.cached_manifest().is_none());

    let mut rx = store.subscribe_progress();
    let installed = store.ensure_asset("auto-pack").await.expect("auto install");
    assert_eq!(installed.size_bytes, archive.len() as u64);
    assert_eq!(installed.disk_size_bytes, Some(uncompressed.len() as u64));
    assert_eq!(
        installed.effective_disk_size_bytes(),
        uncompressed.len() as u64
    );

    let mut phases = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        phases.push(ev.phase);
    }
    assert_eq!(phases.first(), Some(&DownloadPhase::Connecting));
    assert_eq!(phases.last(), Some(&DownloadPhase::Completed));
    server.abort();

    // Missing manifest server must emit Failed after Connecting rather than stalling.
    let bad_router = Router::new().route("/manifest.json", get(|| async { StatusCode::NOT_FOUND }));
    let (bad_base, bad_server) = start_server(bad_router).await;
    let bad_dir = TempDir::new().expect("bad dir");
    let bad_store = AssetStore::new(
        AssetStoreConfig::new(bad_dir.path().to_path_buf())
            .with_manifest_url(Some(bad_base.join("manifest.json").expect("url"))),
    )
    .expect("bad store");
    let mut bad_rx = bad_store.subscribe_progress();
    assert!(bad_store.ensure_asset("auto-pack").await.is_err());
    let mut bad_phases = Vec::new();
    while let Ok(ev) = bad_rx.try_recv() {
        bad_phases.push(ev.phase);
    }
    assert_eq!(bad_phases.first(), Some(&DownloadPhase::Connecting));
    assert_eq!(bad_phases.last(), Some(&DownloadPhase::Failed));
    bad_server.abort();
}

#[tokio::test]
async fn cold_start_manifest_refresh_can_be_cancelled_immediately() {
    let router = Router::new().route(
        "/manifest.json",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            StatusCode::OK
        }),
    );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = Arc::new(
        AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf())
                .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
        )
        .expect("store"),
    );

    let mut rx = store.subscribe_progress();
    let store_dl = Arc::clone(&store);
    let handle = tokio::spawn(async move { store_dl.ensure_asset("blocked").await });

    let connecting = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("received Connecting")
        .expect("progress event");
    assert_eq!(connecting.phase, DownloadPhase::Connecting);
    assert!(
        connecting.task_id > 0,
        "expected non-zero monotonic task_id"
    );

    assert!(store.cancel_download("blocked"));
    let result = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("cancel finishes immediately")
        .expect("join task");
    assert!(matches!(result, Err(AssetStoreError::Cancelled { .. })));

    let terminal = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("received Cancelled")
        .expect("progress event");
    assert_eq!(terminal.phase, DownloadPhase::Cancelled);
    assert_eq!(terminal.task_id, connecting.task_id);
    server.abort();
}

#[tokio::test]
async fn cold_start_cache_hit_and_staging_error_always_emit_terminal_event() {
    // 1. Pre-installed matching asset fetched on cold start (empty manifest cache) must emit
    //    Completed after Connecting instead of stalling.
    let payload = b"already-installed-payload".to_vec();
    let sha = sha256_hex(&payload);
    let manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![AssetManifestEntry {
            id: "hit-pack".to_owned(),
            version: "1".to_owned(),
            format_version: 1,
            format: AssetFormat::File,
            url: "./hit.bin".to_owned(),
            sha256: sha,
            size_bytes: payload.len() as u64,
            entry_filename: Some("model.bin".to_owned()),
            required_files: vec!["model.bin".to_owned()],
            policy: DownloadPolicy::OnDemand,
        }],
    };
    let manifest_json = serde_json::to_string(&manifest).expect("json");
    let asset_hits = Arc::new(AtomicUsize::new(0));
    let asset_hits_c = Arc::clone(&asset_hits);
    let p_c = payload.clone();
    let router =
        Router::new()
            .route(
                "/manifest.json",
                get(move || async move {
                    ([(header::CONTENT_TYPE, "application/json")], manifest_json)
                }),
            )
            .route(
                "/hit.bin",
                get(move || {
                    let hits = Arc::clone(&asset_hits_c);
                    let p = p_c.clone();
                    async move {
                        hits.fetch_add(1, Ordering::Relaxed);
                        p
                    }
                }),
            );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(
        AssetStoreConfig::new(dir.path().to_path_buf())
            .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
    )
    .expect("store");
    let _ = store.ensure_asset("hit-pack").await.expect("first install");
    assert_eq!(asset_hits.load(Ordering::Relaxed), 1);

    // Clear only manifest cache; index.json still holds hit-pack.
    let _ = std::fs::remove_file(dir.path().join("cache").join("manifest.json"));
    let mut rx = store.subscribe_progress();
    let _ = store
        .ensure_asset("hit-pack")
        .await
        .expect("cold-start hit succeeds");
    assert_eq!(asset_hits.load(Ordering::Relaxed), 1);
    let mut phases = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        phases.push(ev.phase);
    }
    assert_eq!(phases.first(), Some(&DownloadPhase::Connecting));
    assert_eq!(phases.last(), Some(&DownloadPhase::Completed));
    server.abort();

    // 2. Staging directory creation failure must emit Failed instead of stalling.
    let bad_dir = TempDir::new().expect("bad dir");
    // Block staging/blocked-stage with a regular file.
    std::fs::create_dir_all(bad_dir.path().join("staging")).expect("mkdir staging");
    std::fs::write(
        bad_dir.path().join("staging").join("blocked-stage"),
        b"file",
    )
    .expect("blocker file");
    let bad_store =
        AssetStore::new(AssetStoreConfig::new(bad_dir.path().to_path_buf())).expect("store");
    let mut bad_rx = bad_store.subscribe_progress();
    let mut bad_entry = sample_file_entry("https://example.com/a.bin", b"abc");
    bad_entry.id = "blocked-stage".to_owned();
    assert!(bad_store.ensure_entry(&bad_entry, None).await.is_err());
    let terminal = bad_rx.try_recv().expect("terminal event emitted");
    assert_eq!(terminal.phase, DownloadPhase::Failed);
}

#[tokio::test]
async fn cancel_between_manifest_and_download_skips_asset_fetch() {
    let manifest_started = Arc::new(tokio::sync::Notify::new());
    let release_manifest = Arc::new(tokio::sync::Notify::new());
    let asset_hits = Arc::new(AtomicUsize::new(0));

    let payload = b"should-not-be-fetched".to_vec();
    let manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![AssetManifestEntry {
            id: "handoff-cancel".to_owned(),
            version: "1".to_owned(),
            format_version: 1,
            format: AssetFormat::File,
            url: "./asset.bin".to_owned(),
            sha256: sha256_hex(&payload),
            size_bytes: payload.len() as u64,
            entry_filename: Some("model.bin".to_owned()),
            required_files: vec!["model.bin".to_owned()],
            policy: DownloadPolicy::OnDemand,
        }],
    };
    let manifest_json = serde_json::to_string(&manifest).expect("json");
    let ms = Arc::clone(&manifest_started);
    let rm = Arc::clone(&release_manifest);
    let ah = Arc::clone(&asset_hits);
    let p_c = payload.clone();
    let router = Router::new()
        .route(
            "/manifest.json",
            get(move || {
                let ms = Arc::clone(&ms);
                let rm = Arc::clone(&rm);
                let mj = manifest_json.clone();
                async move {
                    ms.notify_one();
                    rm.notified().await;
                    ([(header::CONTENT_TYPE, "application/json")], mj)
                }
            }),
        )
        .route(
            "/asset.bin",
            get(move || {
                let ah = Arc::clone(&ah);
                let p = p_c.clone();
                async move {
                    ah.fetch_add(1, Ordering::Relaxed);
                    p
                }
            }),
        );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = Arc::new(
        AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf())
                .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
        )
        .expect("store"),
    );

    let store_dl = Arc::clone(&store);
    let handle = tokio::spawn(async move { store_dl.ensure_asset("handoff-cancel").await });
    manifest_started.notified().await;
    assert!(store.cancel_download("handoff-cancel"));
    release_manifest.notify_one();

    let res = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("finishes promptly")
        .expect("join");
    assert!(matches!(res, Err(AssetStoreError::Cancelled { .. })));
    assert_eq!(asset_hits.load(Ordering::Relaxed), 0);
    server.abort();
}

#[tokio::test]
async fn stale_cached_manifest_refreshes_once_on_404_and_installs_new_version() {
    let manifest_hits = Arc::new(AtomicUsize::new(0));
    let v2_payload = b"fresh-v2-payload".to_vec();
    let v1_manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![AssetManifestEntry {
            id: "stale-pack".to_owned(),
            version: "1".to_owned(),
            format_version: 1,
            format: AssetFormat::File,
            url: "./v1-gone.bin".to_owned(),
            sha256: sha256_hex(b"old-v1"),
            size_bytes: 6,
            entry_filename: Some("model.bin".to_owned()),
            required_files: vec!["model.bin".to_owned()],
            policy: DownloadPolicy::OnDemand,
        }],
    };
    let v2_manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![AssetManifestEntry {
            id: "stale-pack".to_owned(),
            version: "2".to_owned(),
            format_version: 1,
            format: AssetFormat::File,
            url: "./v2-ok.bin".to_owned(),
            sha256: sha256_hex(&v2_payload),
            size_bytes: v2_payload.len() as u64,
            entry_filename: Some("model.bin".to_owned()),
            required_files: vec!["model.bin".to_owned()],
            policy: DownloadPolicy::OnDemand,
        }],
    };
    let mh = Arc::clone(&manifest_hits);
    let v1_json = serde_json::to_string(&v1_manifest).expect("v1");
    let v2_json = serde_json::to_string(&v2_manifest).expect("v2");
    let v2_c = v2_payload.clone();
    let router = Router::new()
        .route(
            "/manifest.json",
            get(move || {
                let mh = Arc::clone(&mh);
                let v1 = v1_json.clone();
                let v2 = v2_json.clone();
                async move {
                    let n = mh.fetch_add(1, Ordering::Relaxed);
                    let body = if n == 0 { v1 } else { v2 };
                    ([(header::CONTENT_TYPE, "application/json")], body)
                }
            }),
        )
        .route("/v1-gone.bin", get(|| async { StatusCode::NOT_FOUND }))
        .route("/v2-ok.bin", get(move || async move { v2_c }));

    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(
        AssetStoreConfig::new(dir.path().to_path_buf())
            .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
    )
    .expect("store");
    // Prime stale v1 manifest in cache.
    let _ = store.refresh_manifest().await.expect("prime v1");
    let installed = store
        .ensure_asset("stale-pack")
        .await
        .expect("retries with refreshed v2 manifest");
    assert_eq!(installed.version, "2");
    assert_eq!(manifest_hits.load(Ordering::Relaxed), 2);
    server.abort();
}

#[tokio::test]
async fn shutdown_interrupts_hanging_manual_refresh_immediately() {
    let router = Router::new().route(
        "/manifest.json",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            StatusCode::OK
        }),
    );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = Arc::new(
        AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf())
                .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
        )
        .expect("store"),
    );

    let store_ref = Arc::clone(&store);
    let refresh_task = tokio::spawn(async move { store_ref.refresh_manifest().await });
    tokio::time::sleep(Duration::from_millis(30)).await;

    tokio::time::timeout(Duration::from_secs(1), store.shutdown_and_drain())
        .await
        .expect("shutdown interrupts hanging refresh immediately");
    let err = tokio::time::timeout(Duration::from_secs(1), refresh_task)
        .await
        .expect("refresh task exits immediately")
        .expect("join");
    assert!(matches!(err, Err(AssetStoreError::Cancelled { .. })));
    server.abort();
}

#[tokio::test]
async fn concurrent_cold_start_refreshes_coalesce_to_single_fetch() {
    let manifest_hits = Arc::new(AtomicUsize::new(0));
    let payload = b"coalesced-cold-start".to_vec();
    let manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![AssetManifestEntry {
            id: "coalesce-pack".to_owned(),
            version: "1".to_owned(),
            format_version: 1,
            format: AssetFormat::File,
            url: "./asset.bin".to_owned(),
            sha256: sha256_hex(&payload),
            size_bytes: payload.len() as u64,
            entry_filename: Some("model.bin".to_owned()),
            required_files: vec!["model.bin".to_owned()],
            policy: DownloadPolicy::OnDemand,
        }],
    };
    let mh = Arc::clone(&manifest_hits);
    let mj = serde_json::to_string(&manifest).expect("json");
    let p_c = payload.clone();
    let router = Router::new()
        .route(
            "/manifest.json",
            get(move || {
                let mh = Arc::clone(&mh);
                let mj = mj.clone();
                async move {
                    mh.fetch_add(1, Ordering::Relaxed);
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    ([(header::CONTENT_TYPE, "application/json")], mj)
                }
            }),
        )
        .route("/asset.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = Arc::new(
        AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf())
                .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
        )
        .expect("store"),
    );

    let s1 = Arc::clone(&store);
    let s2 = Arc::clone(&store);
    let (r1, r2) = tokio::join!(
        s1.ensure_asset("coalesce-pack"),
        s2.ensure_asset("coalesce-pack")
    );
    assert!(r1.is_ok());
    assert!(r2.is_ok());
    assert_eq!(manifest_hits.load(Ordering::Relaxed), 1);
    server.abort();
}

#[tokio::test]
async fn begin_shutdown_unblocks_lifecycle_write_lock_during_manual_refresh() {
    let router = Router::new().route(
        "/manifest.json",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            StatusCode::OK
        }),
    );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = Arc::new(
        AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf())
                .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
        )
        .expect("store"),
    );
    let node_lifecycle = Arc::new(tokio::sync::RwLock::new(true));

    let s_ref = Arc::clone(&store);
    let l_ref = Arc::clone(&node_lifecycle);
    let refresh_task = tokio::spawn(async move {
        let _guard = l_ref.read().await;
        s_ref.refresh_manifest().await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;

    // Mirrors NodeContext::shutdown(): begin_shutdown() -> asset_lifecycle.write() -> shutdown_and_drain().
    store.begin_shutdown();
    // An already-admitted settings update before shutdown_and_drain() can still commit cleanly.
    store
        .set_manifest_url(None)
        .expect("admitted set still commits");
    tokio::time::timeout(Duration::from_secs(1), async {
        let mut gate = node_lifecycle.write().await;
        *gate = false;
    })
    .await
    .expect("begin_shutdown unblocks lifecycle write lock immediately");
    store.shutdown_and_drain().await;

    let refresh_res = tokio::time::timeout(Duration::from_secs(1), refresh_task)
        .await
        .expect("refresh exits immediately")
        .expect("join");
    assert!(matches!(
        refresh_res,
        Err(AssetStoreError::Cancelled { .. })
    ));
    server.abort();
}

#[tokio::test]
async fn validator_panic_emits_terminal_failed_event_and_releases_slot() {
    let payload = b"panic-validator-payload".to_vec();
    let manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![AssetManifestEntry {
            id: "panic-pack".to_owned(),
            version: "1".to_owned(),
            format_version: 1,
            format: AssetFormat::File,
            url: "./panic.bin".to_owned(),
            sha256: sha256_hex(&payload),
            size_bytes: payload.len() as u64,
            entry_filename: Some("model.bin".to_owned()),
            required_files: vec!["model.bin".to_owned()],
            policy: DownloadPolicy::OnDemand,
        }],
    };
    let mj = serde_json::to_string(&manifest).expect("json");
    let p_c = payload.clone();
    let router = Router::new()
        .route(
            "/manifest.json",
            get(move || async move { ([(header::CONTENT_TYPE, "application/json")], mj) }),
        )
        .route("/panic.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(
        AssetStoreConfig::new(dir.path().to_path_buf())
            .with_manifest_url(Some(base.join("manifest.json").expect("url"))),
    )
    .expect("store");
    let mut progress_rx = store.subscribe_progress();

    let panicking_validator: asset_store::AssetValidator =
        Arc::new(|_, _| panic!("synthetic validator panic"));
    let err = store
        .ensure_asset_with_validator("panic-pack", Some(panicking_validator))
        .await
        .expect_err("panicking validator fails install");
    assert!(matches!(err, AssetStoreError::ValidationFailed { .. }));
    assert!(!store.cancel_download("panic-pack"));

    let mut phases = Vec::new();
    while let Ok(ev) = progress_rx.try_recv() {
        phases.push(ev.phase);
    }
    assert_eq!(phases.last().copied(), Some(DownloadPhase::Failed));
    server.abort();
}

#[tokio::test]
async fn concurrent_cold_start_waiter_does_not_respawn_after_cancel() {
    let payload = b"waiter-no-respawn".to_vec();
    let entry = AssetManifestEntry {
        id: "waiter-pack".to_owned(),
        version: "1".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./waiter.bin".to_owned(),
        sha256: sha256_hex(&payload),
        size_bytes: payload.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let manifest = AssetManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_at: None,
        assets: vec![entry],
    };

    struct CancelOnFirstFetch {
        manifest: AssetManifest,
        manifest_entered: Arc<tokio::sync::Notify>,
        manifest_release: Arc<tokio::sync::Notify>,
        fetch_started: Arc<tokio::sync::Notify>,
        fetch_calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl AssetTransport for CancelOnFirstFetch {
        async fn fetch_manifest(&self, _url: &Url) -> Result<AssetManifest, AssetStoreError> {
            self.manifest_entered.notify_waiters();
            self.manifest_release.notified().await;
            Ok(self.manifest.clone())
        }

        async fn fetch_asset(
            &self,
            entry: &AssetManifestEntry,
            _resolved_url: &Url,
            _dest: &TransportDestination,
            _progress: ProgressSink,
            cancel: CancellationToken,
        ) -> Result<TransportOutcome, AssetStoreError> {
            self.fetch_calls.fetch_add(1, Ordering::SeqCst);
            self.fetch_started.notify_waiters();
            cancel.cancelled().await;
            Err(AssetStoreError::Cancelled {
                id: entry.id.clone(),
            })
        }
    }

    let manifest_entered = Arc::new(tokio::sync::Notify::new());
    let manifest_release = Arc::new(tokio::sync::Notify::new());
    let fetch_started = Arc::new(tokio::sync::Notify::new());
    let fetch_calls = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(CancelOnFirstFetch {
        manifest,
        manifest_entered: Arc::clone(&manifest_entered),
        manifest_release: Arc::clone(&manifest_release),
        fetch_started: Arc::clone(&fetch_started),
        fetch_calls: Arc::clone(&fetch_calls),
    });

    let dir = TempDir::new().expect("dir");
    let store = Arc::new(
        AssetStore::with_transport(
            AssetStoreConfig::new(dir.path().to_path_buf()).with_manifest_url(Some(
                Url::parse("https://assets.example/manifest.json").expect("u"),
            )),
            transport,
        )
        .expect("store"),
    );

    let s1 = Arc::clone(&store);
    let t1 = tokio::spawn(async move { s1.ensure_asset("waiter-pack").await });
    manifest_entered.notified().await;

    // Second concurrent cold-start caller joins the pending refresh.
    let s2 = Arc::clone(&store);
    let t2 = tokio::spawn(async move { s2.ensure_asset("waiter-pack").await });
    tokio::time::sleep(Duration::from_millis(20)).await;

    // Release manifest; once A enters fetch_asset, cancel the download.
    manifest_release.notify_waiters();
    fetch_started.notified().await;
    assert!(store.cancel_download("waiter-pack"));

    let r1 = t1.await.expect("join t1");
    let r2 = t2.await.expect("join t2");
    assert!(matches!(r1, Err(AssetStoreError::Cancelled { .. })));
    assert!(matches!(r2, Err(AssetStoreError::Cancelled { .. })));
    assert_eq!(fetch_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stale_cache_retry_respects_remove_without_premature_failed() {
    let v1_bytes = b"stale-v1-installed".to_vec();
    let v2_stale_bytes = b"stale-v2-missing".to_vec();
    let v3_fresh_bytes = b"fresh-v3-available".to_vec();

    let v1_entry = AssetManifestEntry {
        id: "retry-remove-pack".to_owned(),
        version: "1".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v1.bin".to_owned(),
        sha256: sha256_hex(&v1_bytes),
        size_bytes: v1_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let v2_entry = AssetManifestEntry {
        id: "retry-remove-pack".to_owned(),
        version: "2".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v2-gone.bin".to_owned(),
        sha256: sha256_hex(&v2_stale_bytes),
        size_bytes: v2_stale_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let v3_entry = AssetManifestEntry {
        id: "retry-remove-pack".to_owned(),
        version: "3".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v3-ok.bin".to_owned(),
        sha256: sha256_hex(&v3_fresh_bytes),
        size_bytes: v3_fresh_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };

    struct StaleRetryTransport {
        v2: AssetManifestEntry,
        v3: AssetManifestEntry,
        v1_bytes: Vec<u8>,
        v3_bytes: Vec<u8>,
        manifest_calls: Arc<AtomicUsize>,
        retry_refresh_entered: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl AssetTransport for StaleRetryTransport {
        async fn fetch_manifest(&self, _url: &Url) -> Result<AssetManifest, AssetStoreError> {
            let n = self.manifest_calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                Ok(AssetManifest {
                    schema_version: MANIFEST_SCHEMA_VERSION,
                    generated_at: None,
                    assets: vec![self.v2.clone()],
                })
            } else {
                self.retry_refresh_entered.notify_waiters();
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(AssetManifest {
                    schema_version: MANIFEST_SCHEMA_VERSION,
                    generated_at: None,
                    assets: vec![self.v3.clone()],
                })
            }
        }

        async fn fetch_asset(
            &self,
            entry: &AssetManifestEntry,
            resolved_url: &Url,
            dest: &TransportDestination,
            _progress: ProgressSink,
            _cancel: CancellationToken,
        ) -> Result<TransportOutcome, AssetStoreError> {
            if entry.version == "1" {
                std::fs::write(&dest.part_path, &self.v1_bytes)?;
                return Ok(TransportOutcome::DownloadedFile {
                    path: dest.part_path.clone(),
                });
            }
            if entry.version == "2" {
                return Err(AssetStoreError::HttpStatus {
                    status: 404,
                    url: resolved_url.to_string(),
                    message: "not found".to_owned(),
                });
            }
            std::fs::write(&dest.part_path, &self.v3_bytes)?;
            Ok(TransportOutcome::DownloadedFile {
                path: dest.part_path.clone(),
            })
        }
    }

    let retry_refresh_entered = Arc::new(tokio::sync::Notify::new());
    let transport = Arc::new(StaleRetryTransport {
        v2: v2_entry,
        v3: v3_entry,
        v1_bytes,
        v3_bytes: v3_fresh_bytes,
        manifest_calls: Arc::new(AtomicUsize::new(0)),
        retry_refresh_entered: Arc::clone(&retry_refresh_entered),
    });

    let dir = TempDir::new().expect("dir");
    let base_url = Url::parse("https://assets.example/manifest.json").expect("u");
    let store = Arc::new(
        AssetStore::with_transport(
            AssetStoreConfig::new(dir.path().to_path_buf())
                .with_manifest_url(Some(base_url.clone())),
            transport,
        )
        .expect("store"),
    );

    // Install v1 first, then prime stale v2 cache.
    store
        .ensure_entry(&v1_entry, Some(&base_url))
        .await
        .expect("install v1");
    store.refresh_manifest().await.expect("prime stale v2");

    let mut progress_rx = store.subscribe_progress();
    let s_dl = Arc::clone(&store);
    let update_task = tokio::spawn(async move { s_dl.ensure_asset("retry-remove-pack").await });

    // Wait until the stale-cache 404 enters the in-task manifest refresh.
    retry_refresh_entered.notified().await;
    let mut phases_so_far = Vec::new();
    while let Ok(ev) = progress_rx.try_recv() {
        phases_so_far.push(ev.phase);
    }
    assert!(
        !phases_so_far.contains(&DownloadPhase::Failed),
        "stale retry must not emit premature Failed: {phases_so_far:?}"
    );

    // Removing the asset cancels the tracked stale retry and deletes v1 cleanly.
    let removed = tokio::time::timeout(
        Duration::from_secs(1),
        store.remove_asset_async("retry-remove-pack"),
    )
    .await
    .expect("remove finishes without waiting for hung retry")
    .expect("remove ok");
    assert!(removed);

    let update_res = tokio::time::timeout(Duration::from_secs(1), update_task)
        .await
        .expect("update task exits")
        .expect("join");
    assert!(matches!(update_res, Err(AssetStoreError::Cancelled { .. })));
    assert!(store.installed_asset("retry-remove-pack").is_none());

    let mut remaining_phases = Vec::new();
    while let Ok(ev) = progress_rx.try_recv() {
        remaining_phases.push(ev.phase);
    }
    assert!(
        !remaining_phases.contains(&DownloadPhase::Failed),
        "cancelled stale retry must emit Cancelled, not Failed: {remaining_phases:?}"
    );
    assert_eq!(
        remaining_phases.last().copied(),
        Some(DownloadPhase::Cancelled)
    );
}

#[tokio::test]
async fn cached_ensure_waiting_on_other_task_aborts_when_source_changes() {
    let v1_bytes = b"old-running-version".to_vec();
    let v2_bytes = b"cached-source-a-version".to_vec();
    let v1_entry = AssetManifestEntry {
        id: "gen-pack".to_owned(),
        version: "1".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v1.bin".to_owned(),
        sha256: sha256_hex(&v1_bytes),
        size_bytes: v1_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let v2_entry = AssetManifestEntry {
        id: "gen-pack".to_owned(),
        version: "2".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v2.bin".to_owned(),
        sha256: sha256_hex(&v2_bytes),
        size_bytes: v2_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };

    struct GenCheckTransport {
        v2_entry: AssetManifestEntry,
        v1_bytes: Vec<u8>,
        v2_bytes: Vec<u8>,
        v1_started: Arc<tokio::sync::Notify>,
        v1_release: Arc<tokio::sync::Notify>,
        v2_fetches: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl AssetTransport for GenCheckTransport {
        async fn fetch_manifest(&self, _url: &Url) -> Result<AssetManifest, AssetStoreError> {
            Ok(AssetManifest {
                schema_version: MANIFEST_SCHEMA_VERSION,
                generated_at: None,
                assets: vec![self.v2_entry.clone()],
            })
        }

        async fn fetch_asset(
            &self,
            entry: &AssetManifestEntry,
            _resolved_url: &Url,
            dest: &TransportDestination,
            _progress: ProgressSink,
            _cancel: CancellationToken,
        ) -> Result<TransportOutcome, AssetStoreError> {
            if entry.version == "1" {
                self.v1_started.notify_waiters();
                self.v1_release.notified().await;
                std::fs::write(&dest.part_path, &self.v1_bytes)?;
            } else {
                self.v2_fetches.fetch_add(1, Ordering::SeqCst);
                std::fs::write(&dest.part_path, &self.v2_bytes)?;
            }
            Ok(TransportOutcome::DownloadedFile {
                path: dest.part_path.clone(),
            })
        }
    }

    let v1_started = Arc::new(tokio::sync::Notify::new());
    let v1_release = Arc::new(tokio::sync::Notify::new());
    let v2_fetches = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(GenCheckTransport {
        v2_entry,
        v1_bytes,
        v2_bytes,
        v1_started: Arc::clone(&v1_started),
        v1_release: Arc::clone(&v1_release),
        v2_fetches: Arc::clone(&v2_fetches),
    });

    let dir = TempDir::new().expect("dir");
    let base_url = Url::parse("https://source-a.example/manifest.json").expect("u");
    let store = Arc::new(
        AssetStore::with_transport(
            AssetStoreConfig::new(dir.path().to_path_buf())
                .with_manifest_url(Some(base_url.clone())),
            transport,
        )
        .expect("store"),
    );
    store.refresh_manifest().await.expect("cache v2");

    // Start v1 transfer so cached ensure_asset(v2) enters WaitDifferent.
    let s1 = Arc::clone(&store);
    let base_for_v1 = base_url.clone();
    let t1 = tokio::spawn(async move { s1.ensure_entry(&v1_entry, Some(&base_for_v1)).await });
    v1_started.notified().await;

    let s2 = Arc::clone(&store);
    let t2 = tokio::spawn(async move { s2.ensure_asset("gen-pack").await });
    tokio::time::sleep(Duration::from_millis(20)).await;

    // Switch manifest source to Disabled while cached caller is waiting.
    store.set_manifest_url(None).expect("disable source");
    v1_release.notify_waiters();

    assert!(t1.await.expect("join t1").is_ok());
    let r2 = t2.await.expect("join t2");
    assert!(matches!(r2, Err(AssetStoreError::Cancelled { .. })));
    assert_eq!(v2_fetches.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn stale_cache_retry_target_switch_coalesces_waiter_on_cancel_and_remove() {
    let v1_bytes = b"stale-switch-v1".to_vec();
    let v2_bytes = b"stale-switch-v2".to_vec();
    let v3_bytes = b"stale-switch-v3".to_vec();

    let v1_entry = AssetManifestEntry {
        id: "switch-pack".to_owned(),
        version: "1".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v1-gone.bin".to_owned(),
        sha256: sha256_hex(&v1_bytes),
        size_bytes: v1_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let v2_entry = AssetManifestEntry {
        id: "switch-pack".to_owned(),
        version: "2".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v2-block.bin".to_owned(),
        sha256: sha256_hex(&v2_bytes),
        size_bytes: v2_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let v3_entry = AssetManifestEntry {
        id: "switch-pack".to_owned(),
        version: "3".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v3-block.bin".to_owned(),
        sha256: sha256_hex(&v3_bytes),
        size_bytes: v3_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };

    struct SwitchCancelTransport {
        manifests: Vec<AssetManifestEntry>,
        manifest_calls: Arc<AtomicUsize>,
        v1_bytes: Vec<u8>,
        blocked_version: String,
        blocked_started: Arc<tokio::sync::Notify>,
        blocked_fetches: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl AssetTransport for SwitchCancelTransport {
        async fn fetch_manifest(&self, _url: &Url) -> Result<AssetManifest, AssetStoreError> {
            let idx = self.manifest_calls.fetch_add(1, Ordering::SeqCst);
            let entry = self
                .manifests
                .get(idx)
                .unwrap_or_else(|| self.manifests.last().expect("last"))
                .clone();
            Ok(AssetManifest {
                schema_version: MANIFEST_SCHEMA_VERSION,
                generated_at: None,
                assets: vec![entry],
            })
        }

        async fn fetch_asset(
            &self,
            entry: &AssetManifestEntry,
            resolved_url: &Url,
            dest: &TransportDestination,
            _progress: ProgressSink,
            cancel: CancellationToken,
        ) -> Result<TransportOutcome, AssetStoreError> {
            if entry.version == "0" {
                std::fs::write(&dest.part_path, &self.v1_bytes)?;
                return Ok(TransportOutcome::DownloadedFile {
                    path: dest.part_path.clone(),
                });
            }
            if entry.version == self.blocked_version {
                self.blocked_fetches.fetch_add(1, Ordering::SeqCst);
                self.blocked_started.notify_waiters();
                cancel.cancelled().await;
                return Err(AssetStoreError::Cancelled {
                    id: entry.id.clone(),
                });
            }
            Err(AssetStoreError::HttpStatus {
                status: 404,
                url: resolved_url.to_string(),
                message: "not found".to_owned(),
            })
        }
    }

    // Part 1: A starts from stale v1, 404 -> refreshes to v2 and blocks in fetch_asset(v2).
    // B calls ensure_asset reading refreshed v2, joins A; cancel returns Cancelled to both and
    // never respawns a second v2 fetch.
    let v2_started = Arc::new(tokio::sync::Notify::new());
    let v2_fetches = Arc::new(AtomicUsize::new(0));
    let transport_cancel = Arc::new(SwitchCancelTransport {
        manifests: vec![v1_entry.clone(), v2_entry.clone()],
        manifest_calls: Arc::new(AtomicUsize::new(0)),
        v1_bytes: v1_bytes.clone(),
        blocked_version: "2".to_owned(),
        blocked_started: Arc::clone(&v2_started),
        blocked_fetches: Arc::clone(&v2_fetches),
    });
    let dir1 = TempDir::new().expect("dir1");
    let base_url = Url::parse("https://assets.example/manifest.json").expect("u");
    let store1 = Arc::new(
        AssetStore::with_transport(
            AssetStoreConfig::new(dir1.path().to_path_buf())
                .with_manifest_url(Some(base_url.clone())),
            transport_cancel,
        )
        .expect("store1"),
    );
    store1.refresh_manifest().await.expect("cache v1");

    let s1a = Arc::clone(&store1);
    let ta = tokio::spawn(async move { s1a.ensure_asset("switch-pack").await });
    v2_started.notified().await;

    let s1b = Arc::clone(&store1);
    let tb = tokio::spawn(async move { s1b.ensure_asset("switch-pack").await });
    tokio::time::sleep(Duration::from_millis(20)).await;

    assert!(store1.cancel_download("switch-pack"));
    let ra = ta.await.expect("join ta");
    let rb = tb.await.expect("join tb");
    assert!(matches!(ra, Err(AssetStoreError::Cancelled { .. })));
    assert!(matches!(rb, Err(AssetStoreError::Cancelled { .. })));
    assert_eq!(v2_fetches.load(Ordering::SeqCst), 1);

    // Part 2: Same race under remove_asset_async when an older version (v0) is installed;
    // B must not reinstall v3 after remove completes.
    let v0_entry = AssetManifestEntry {
        id: "switch-pack".to_owned(),
        version: "0".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "./v0.bin".to_owned(),
        sha256: sha256_hex(&v1_bytes),
        size_bytes: v1_bytes.len() as u64,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let v3_started = Arc::new(tokio::sync::Notify::new());
    let v3_fetches = Arc::new(AtomicUsize::new(0));
    let transport_remove = Arc::new(SwitchCancelTransport {
        manifests: vec![v1_entry, v3_entry],
        manifest_calls: Arc::new(AtomicUsize::new(0)),
        v1_bytes,
        blocked_version: "3".to_owned(),
        blocked_started: Arc::clone(&v3_started),
        blocked_fetches: Arc::clone(&v3_fetches),
    });
    let dir2 = TempDir::new().expect("dir2");
    let store2 = Arc::new(
        AssetStore::with_transport(
            AssetStoreConfig::new(dir2.path().to_path_buf())
                .with_manifest_url(Some(base_url.clone())),
            transport_remove,
        )
        .expect("store2"),
    );
    store2
        .ensure_entry(&v0_entry, Some(&base_url))
        .await
        .expect("install v0");
    store2.refresh_manifest().await.expect("cache stale v1");

    let s2a = Arc::clone(&store2);
    let ta2 = tokio::spawn(async move { s2a.ensure_asset("switch-pack").await });
    v3_started.notified().await;

    let s2b = Arc::clone(&store2);
    let tb2 = tokio::spawn(async move { s2b.ensure_asset("switch-pack").await });
    tokio::time::sleep(Duration::from_millis(20)).await;

    let removed = store2
        .remove_asset_async("switch-pack")
        .await
        .expect("remove ok");
    assert!(removed);
    let ra2 = ta2.await.expect("join ta2");
    let rb2 = tb2.await.expect("join tb2");
    assert!(matches!(ra2, Err(AssetStoreError::Cancelled { .. })));
    assert!(matches!(rb2, Err(AssetStoreError::Cancelled { .. })));
    assert!(store2.installed_asset("switch-pack").is_none());
    assert_eq!(v3_fetches.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn installed_fast_return_runs_hooks_and_reinstalls_damaged_copy() {
    let payload = b"valid-model-bytes-12345".to_vec();
    let p_c = payload.clone();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&hits);
    let router = Router::new().route(
        "/model.bin",
        get(move || {
            let body = p_c.clone();
            let hits = Arc::clone(&hits_c);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                body
            }
        }),
    );
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let entry = sample_file_entry(base.join("model.bin").expect("u").as_str(), &payload);

    // 1. Install without hooks (simulating already-on-disk asset whose startup activation failed).
    let initial = store.ensure_entry(&entry, None).await.expect("install");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // 2. Subsequent ensure_entry_with_hooks MUST invoke validator + activator even on cache hit.
    let activated_count = Arc::new(AtomicUsize::new(0));
    let act_c = Arc::clone(&activated_count);
    let hooks = asset_store::InstallHooks {
        validator: Some(Arc::new(|dir, _| {
            let bytes = std::fs::read(dir.join("model.bin")).map_err(|e| e.to_string())?;
            if bytes == b"valid-model-bytes-12345" {
                Ok(())
            } else {
                Err("corrupt content".to_owned())
            }
        })),
        activator: Some(Arc::new(move |_| {
            act_c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })),
        rollback: None,
    };
    let reused = store
        .ensure_entry_with_hooks(&entry, None, hooks.clone())
        .await
        .expect("re-activate existing match");
    assert_eq!(reused.dir_rel_path, initial.dir_rel_path);
    assert_eq!(activated_count.load(Ordering::SeqCst), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // 3. Same-length on-disk corruption fails validator -> evicts damaged copy & downloads fresh.
    std::fs::write(
        initial.dir_path().join("model.bin"),
        b"CORRUPT-BYTES-999999999",
    )
    .expect("corrupt installed file with exact same length");
    let repaired = store
        .ensure_entry_with_hooks(&entry, None, hooks)
        .await
        .expect("reinstall damaged copy");
    assert_ne!(repaired.dir_rel_path, initial.dir_rel_path);
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert_eq!(activated_count.load(Ordering::SeqCst), 2);
    assert_eq!(
        std::fs::read(repaired.dir_path().join("model.bin")).expect("read repaired"),
        payload
    );
    server.abort();
}

#[tokio::test]
async fn load_index_preserves_corrupt_file_and_rejects_unreadable_index() {
    let dir = TempDir::new().expect("dir");
    let index_path = dir.path().join("index.json");

    // 1. Corrupt JSON is backed up rather than silently overwritten.
    std::fs::write(&index_path, b"{ not valid json").expect("write corrupt index");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf()))
        .expect("recovers by backing up corrupt index");
    assert!(store.list_installed().is_empty());
    let backups: Vec<_> = std::fs::read_dir(dir.path())
        .expect("readdir")
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("index.json.corrupt-")
        })
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        std::fs::read(backups[0].path()).expect("read backup"),
        b"{ not valid json"
    );

    // 2. Non-NotFound read error (e.g., index.json replaced by a directory) fails store creation.
    let dir2 = TempDir::new().expect("dir2");
    std::fs::create_dir(dir2.path().join("index.json")).expect("mkdir blocker");
    assert!(AssetStore::new(AssetStoreConfig::new(dir2.path().to_path_buf())).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn remove_asset_preserves_index_when_directory_deletion_fails() {
    use std::os::unix::fs::PermissionsExt;

    let payload = b"remove-rollback-payload".to_vec();
    let p_c = payload.clone();
    let router = Router::new().route("/rmfail.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let entry = sample_file_entry(base.join("rmfail.bin").expect("u").as_str(), &payload);
    let installed = store.ensure_entry(&entry, None).await.expect("install");

    // Make the asset's blob directory read-only so fs::remove_dir_all fails on its child file.
    let target_dir = installed.dir_path();
    std::fs::set_permissions(&target_dir, std::fs::Permissions::from_mode(0o555))
        .expect("chmod 555");

    let res = store.remove_asset_async(&entry.id).await;
    // Restore permissions immediately so TempDir cleanup always succeeds.
    std::fs::set_permissions(&target_dir, std::fs::Permissions::from_mode(0o755))
        .expect("chmod 755");

    assert!(res.is_err(), "remove_dir_all failure must propagate");
    assert!(
        store.installed_asset(&entry.id).is_some(),
        "index record must be preserved for retry when deletion fails"
    );
    // Retry succeeds cleanly once filesystem permissions are restored.
    assert!(
        store
            .remove_asset_async(&entry.id)
            .await
            .expect("retry remove")
    );
    assert!(store.installed_asset(&entry.id).is_none());
    assert!(!target_dir.exists());
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_install_during_removal_and_rollback_preserves_other_asset() {
    use std::os::unix::fs::PermissionsExt;

    let payload_a = b"asset-a-payload".to_vec();
    let payload_b = b"asset-b-payload".to_vec();
    let payload_c = b"asset-c-payload".to_vec();
    let pa = payload_a.clone();
    let pb = payload_b.clone();
    let pc = payload_c.clone();
    let router = Router::new()
        .route("/a.bin", get(move || async move { pa }))
        .route("/b.bin", get(move || async move { pb }))
        .route("/c.bin", get(move || async move { pc }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store =
        Arc::new(AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store"));

    let mut entry_a = sample_file_entry(base.join("a.bin").expect("u").as_str(), &payload_a);
    entry_a.id = "asset-a".to_owned();
    let mut entry_b = sample_file_entry(base.join("b.bin").expect("u").as_str(), &payload_b);
    entry_b.id = "asset-b".to_owned();
    let mut entry_c = sample_file_entry(base.join("c.bin").expect("u").as_str(), &payload_c);
    entry_c.id = "asset-c".to_owned();

    // Case 1: B commits while A is inside its deactivator (between index update and dir deletion).
    store.ensure_entry(&entry_a, None).await.expect("install a");
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let e_c = Arc::clone(&entered);
    let r_c = Arc::clone(&release);
    let rt = tokio::runtime::Handle::current();
    let deactivator: asset_store::AssetDeactivator = Arc::new(move || {
        e_c.notify_one();
        rt.block_on(r_c.notified());
    });
    let s_rm = Arc::clone(&store);
    let rm_task = tokio::spawn(async move {
        s_rm.remove_asset_async_with_hook("asset-a", Some(deactivator))
            .await
    });
    entered.notified().await;
    store.ensure_entry(&entry_b, None).await.expect("install b");
    release.notify_one();
    assert!(rm_task.await.expect("join").expect("remove a"));
    assert!(store.installed_asset("asset-a").is_none());
    assert!(store.installed_asset("asset-b").is_some());
    let reopened =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("reopen 1");
    assert!(reopened.installed_asset("asset-a").is_none());
    assert!(reopened.installed_asset("asset-b").is_some());

    // Case 2: C commits while A's removal fails on remove_dir_all -> rollback restores ONLY A,
    // preserving both B and C in memory and on disk.
    let installed_a2 = store
        .ensure_entry(&entry_a, None)
        .await
        .expect("reinstall a");
    let a2_dir = installed_a2.dir_path();
    std::fs::set_permissions(&a2_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod 555");

    let entered2 = Arc::new(tokio::sync::Notify::new());
    let release2 = Arc::new(tokio::sync::Notify::new());
    let e_c2 = Arc::clone(&entered2);
    let r_c2 = Arc::clone(&release2);
    let rt2 = tokio::runtime::Handle::current();
    let deactivator2: asset_store::AssetDeactivator = Arc::new(move || {
        e_c2.notify_one();
        rt2.block_on(r_c2.notified());
    });
    let s_rm2 = Arc::clone(&store);
    let rm_task2 = tokio::spawn(async move {
        s_rm2
            .remove_asset_async_with_hook("asset-a", Some(deactivator2))
            .await
    });
    entered2.notified().await;
    store.ensure_entry(&entry_c, None).await.expect("install c");
    release2.notify_one();
    let rm_res = rm_task2.await.expect("join");
    std::fs::set_permissions(&a2_dir, std::fs::Permissions::from_mode(0o755)).expect("chmod 755");
    assert!(rm_res.is_err());

    assert!(store.installed_asset("asset-a").is_some());
    assert!(store.installed_asset("asset-b").is_some());
    assert!(store.installed_asset("asset-c").is_some());
    let reopened2 =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("reopen 2");
    assert!(reopened2.installed_asset("asset-a").is_some());
    assert!(reopened2.installed_asset("asset-b").is_some());
    assert!(reopened2.installed_asset("asset-c").is_some());
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn damaged_copy_eviction_failure_propagates_instead_of_looping() {
    use std::os::unix::fs::PermissionsExt;

    let payload = b"non-deletable-damaged-payload".to_vec();
    let p_c = payload.clone();
    let router = Router::new().route("/evictfail.bin", get(move || async move { p_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let entry = sample_file_entry(base.join("evictfail.bin").expect("u").as_str(), &payload);
    let installed = store.ensure_entry(&entry, None).await.expect("install");

    let target_dir = installed.dir_path();
    std::fs::set_permissions(&target_dir, std::fs::Permissions::from_mode(0o555))
        .expect("chmod 555");

    let hooks = asset_store::InstallHooks {
        validator: Some(Arc::new(|_, _| Err("damaged".to_owned()))),
        activator: None,
        rollback: None,
    };
    let res = tokio::time::timeout(
        Duration::from_secs(2),
        store.ensure_entry_with_hooks(&entry, None, hooks),
    )
    .await
    .expect("must not spin in revalidation loop");

    std::fs::set_permissions(&target_dir, std::fs::Permissions::from_mode(0o755))
        .expect("chmod 755");
    assert!(matches!(res, Err(AssetStoreError::Io(_))));
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn partial_directory_deletion_preserves_index_and_allows_retry_cleanup() {
    use std::os::unix::fs::PermissionsExt;

    let archive = build_tar_gz(&[
        ("required.bin", b"req-data" as &[u8]),
        ("sub/locked.bin", b"lock"),
    ]);
    let a_c = archive.clone();
    let router = Router::new().route("/partial.tar.gz", get(move || async move { a_c }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
    let entry = AssetManifestEntry {
        id: "partial-rm".to_owned(),
        version: "1".to_owned(),
        format_version: 1,
        format: AssetFormat::TarGz,
        url: base.join("partial.tar.gz").expect("u").to_string(),
        sha256: sha256_hex(&archive),
        size_bytes: archive.len() as u64,
        entry_filename: None,
        required_files: vec!["required.bin".to_owned(), "sub/locked.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let installed = store.ensure_entry(&entry, None).await.expect("install");
    let target_dir = installed.dir_path();
    let sub_dir = target_dir.join("sub");
    // Deterministically damage the installation by deleting `required.bin` before locking `sub/`,
    // rather than relying on `remove_dir_all` traversal order across filesystems.
    std::fs::remove_file(target_dir.join("required.bin")).expect("remove required.bin");
    std::fs::set_permissions(&sub_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod sub");

    let err = store.remove_asset_async(&entry.id).await;
    assert!(err.is_err());

    // `installed_asset` must report None because `required.bin` is missing, while `indexed_asset`
    // and `list_indexed` preserve ownership across store reopen so retrying after unlocking cleans
    // up cleanly.
    assert!(store.installed_asset(&entry.id).is_none());
    assert!(store.indexed_asset(&entry.id).is_some());
    assert_eq!(store.list_indexed().len(), 1);
    let reopened =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("reopen");
    assert!(reopened.installed_asset(&entry.id).is_none());
    assert!(reopened.indexed_asset(&entry.id).is_some());
    assert_eq!(reopened.list_indexed().len(), 1);

    std::fs::set_permissions(&sub_dir, std::fs::Permissions::from_mode(0o755)).expect("unlock sub");
    assert!(
        reopened
            .remove_asset_async(&entry.id)
            .await
            .expect("retry cleanup")
    );
    assert!(reopened.indexed_asset(&entry.id).is_none());
    assert!(!target_dir.exists());
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn startup_sweeps_orphaned_blob_dirs_unless_index_missing_or_corrupt_backup_present() {
    use std::os::unix::fs::PermissionsExt;

    let v1_bytes = b"orphan-sweep-v1".to_vec();
    let v2_bytes = b"orphan-sweep-v2".to_vec();
    let b1 = v1_bytes.clone();
    let b2 = v2_bytes.clone();
    let router = Router::new()
        .route("/v1.bin", get(move || async move { b1 }))
        .route("/v2.bin", get(move || async move { b2 }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");

    let mut entry_v1 = sample_file_entry(base.join("v1.bin").expect("u").as_str(), &v1_bytes);
    entry_v1.id = "sweep-pack".to_owned();
    entry_v1.version = "1".to_owned();
    let mut entry_v2 = sample_file_entry(base.join("v2.bin").expect("u").as_str(), &v2_bytes);
    entry_v2.id = "sweep-pack".to_owned();
    entry_v2.version = "2".to_owned();

    // 1. Lock v1 directory during upgrade so post-commit deletion fails, then add a simulated
    // crash orphan dir; reopen after unlocking must sweep both while keeping v2 intact.
    let installed_v1 = store
        .ensure_entry(&entry_v1, None)
        .await
        .expect("install v1");
    let v1_dir = installed_v1.dir_path();
    std::fs::set_permissions(&v1_dir, std::fs::Permissions::from_mode(0o555)).expect("lock v1");

    let installed_v2 = store
        .ensure_entry(&entry_v2, None)
        .await
        .expect("upgrade v2");
    let v2_dir = installed_v2.dir_path();
    assert!(v1_dir.exists(), "locked v1 dir remains as an orphan");
    assert!(v2_dir.exists());

    let crash_orphan = dir.path().join("blobs/sweep-pack/crash-orphan-dir");
    std::fs::create_dir_all(&crash_orphan).expect("mkdir crash orphan");
    std::fs::write(crash_orphan.join("model.bin"), b"stale").expect("write crash orphan");

    // 2. While an index.json.corrupt-* backup exists, reopen must NOT sweep any blob directories.
    let backup = dir.path().join("index.json.corrupt-12345");
    std::fs::write(&backup, b"backup").expect("write backup");
    std::fs::set_permissions(&v1_dir, std::fs::Permissions::from_mode(0o755)).expect("unlock v1");

    let _store_with_backup =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("open w/ backup");
    assert!(v1_dir.exists(), "backup file must suppress orphan sweep");
    assert!(
        crash_orphan.exists(),
        "backup file must suppress orphan sweep"
    );
    assert!(v2_dir.exists());

    // 3. Once the backup file is gone, reopening sweeps both v1 and crash_orphan while keeping v2.
    std::fs::remove_file(&backup).expect("remove backup");
    let reopened =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("open sweep");
    assert!(!v1_dir.exists(), "superseded v1 orphan must be swept");
    assert!(!crash_orphan.exists(), "crash orphan must be swept");
    assert!(v2_dir.exists(), "active indexed v2 dir must stay intact");
    assert_eq!(
        reopened.installed_asset("sweep-pack").expect("v2").version,
        "2"
    );

    // 4. When index.json is missing entirely, opening must NOT sweep existing blob directories.
    let dir_no_idx = TempDir::new().expect("dir_no_idx");
    let preserved = dir_no_idx.path().join("blobs/some-asset/existing-dir");
    std::fs::create_dir_all(&preserved).expect("mkdir preserved");
    std::fs::write(preserved.join("model.bin"), b"keep").expect("write preserved");
    let _no_idx_store =
        AssetStore::new(AssetStoreConfig::new(dir_no_idx.path().to_path_buf())).expect("open");
    assert!(preserved.exists(), "missing index must not sweep blobs");

    server.abort();
}

#[tokio::test]
async fn concurrent_open_skips_orphan_sweep_while_install_holds_store_lock() {
    use std::path::PathBuf;
    use std::sync::mpsc;

    use asset_store::InstallHooks;
    use tokio::sync::oneshot;

    let payload = b"in-flight-lock-payload".to_vec();
    let body = payload.clone();
    let router = Router::new().route("/pack.bin", get(move || async move { body }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");
    let store =
        Arc::new(AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store"));

    // Seed an initial index.json so subsequent opens would otherwise enable orphan sweeping.
    let mut seed = sample_file_entry(base.join("pack.bin").expect("u").as_str(), &payload);
    seed.id = "seed-pack".to_owned();
    store.ensure_entry(&seed, None).await.expect("seed install");

    // Pre-create an unindexed orphan dir to observe whether concurrent open skips sweeping.
    let unindexed_orphan = dir.path().join("blobs/seed-pack/preexisting-orphan");
    std::fs::create_dir_all(&unindexed_orphan).expect("mkdir orphan");
    std::fs::write(unindexed_orphan.join("stale.bin"), b"stale").expect("write stale");

    // Pause Process A inside activator (after publish_staged_dir, before commit_index_locked)
    // while holding the shared cross-process store lock.
    let (entered_tx, entered_rx) = oneshot::channel::<PathBuf>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let entered_tx = Arc::new(std::sync::Mutex::new(Some(entered_tx)));
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let hooks = InstallHooks {
        validator: None,
        activator: Some(Arc::new(move |candidate| {
            if let Some(tx) = entered_tx.lock().unwrap().take() {
                let _ = tx.send(candidate.dir_path());
            }
            let _ = release_rx.lock().unwrap().recv();
            Ok(())
        })),
        rollback: None,
    };

    let mut target = sample_file_entry(base.join("pack.bin").expect("u").as_str(), &payload);
    target.id = "inflight-pack".to_owned();
    let store_bg = Arc::clone(&store);
    let target_bg = target.clone();
    let install_task = tokio::spawn(async move {
        store_bg
            .ensure_entry_with_hooks(&target_bg, None, hooks)
            .await
    });

    let published_dir = entered_rx.await.expect("activator reached");
    assert!(
        published_dir.exists(),
        "candidate dir is published before index commit"
    );

    // Simulating a second app instance opening the same store root during Process A's
    // publish-through-commit window: open must succeed promptly, skip orphan sweep, and keep
    // Process A's published candidate directory intact.
    let _second =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("second open");
    assert!(
        published_dir.exists(),
        "second open must not sweep an in-flight published directory"
    );
    assert!(
        unindexed_orphan.exists(),
        "second open must defer orphan sweep while store lock is held"
    );

    // Release Process A to finish committing index.json.
    release_tx.send(()).expect("release activator");
    let installed = install_task
        .await
        .expect("join install")
        .expect("install succeeds");
    assert_eq!(installed.dir_path(), published_dir);
    assert!(store.installed_asset("inflight-pack").is_some());

    // Once Process A drops the shared lock, a later open acquires the exclusive lock, sweeps the
    // real orphan, and preserves the newly committed installation.
    let later =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("later open");
    assert!(
        !unindexed_orphan.exists(),
        "later open must retry and sweep real orphan"
    );
    assert!(later.installed_asset("inflight-pack").is_some());
    assert!(published_dir.exists());

    server.abort();
}

#[tokio::test]
async fn materialized_dir_inside_managed_blobs_is_rejected_and_indexed_external_path_protected() {
    struct FixedDirTransport {
        dir: std::path::PathBuf,
    }

    #[async_trait::async_trait]
    impl AssetTransport for FixedDirTransport {
        async fn fetch_manifest(
            &self,
            _manifest_url: &Url,
        ) -> Result<AssetManifest, AssetStoreError> {
            Err(AssetStoreError::ManifestNotConfigured)
        }

        async fn fetch_asset(
            &self,
            _entry: &AssetManifestEntry,
            _resolved_url: &Url,
            _dest: &TransportDestination,
            _progress: ProgressSink,
            _cancel: CancellationToken,
        ) -> Result<TransportOutcome, AssetStoreError> {
            Ok(TransportOutcome::MaterializedDir {
                path: self.dir.clone(),
            })
        }
    }

    let dir = TempDir::new().expect("dir");
    let inside_blobs = dir.path().join("blobs/ext-pack/v1");
    std::fs::create_dir_all(&inside_blobs).expect("mkdir inside blobs");
    std::fs::write(inside_blobs.join("model.bin"), b"external-bytes").expect("write model");

    // 1. Installing a MaterializedDir inside `<root>/blobs` must be rejected at install time
    // without deleting the external files.
    let transport = Arc::new(FixedDirTransport {
        dir: inside_blobs.clone(),
    });
    let store =
        AssetStore::with_transport(AssetStoreConfig::new(dir.path().to_path_buf()), transport)
            .expect("open store");
    let entry = AssetManifestEntry {
        id: "ext-pack".to_owned(),
        version: "1".to_owned(),
        format_version: 1,
        format: AssetFormat::File,
        url: "https://example.invalid/ext.bin".to_owned(),
        sha256: sha256_hex(b"external-bytes"),
        size_bytes: 14,
        entry_filename: Some("model.bin".to_owned()),
        required_files: vec!["model.bin".to_owned()],
        policy: DownloadPolicy::OnDemand,
    };
    let err = store.ensure_entry(&entry, None).await;
    assert!(
        matches!(err, Err(AssetStoreError::ValidationFailed { .. })),
        "MaterializedDir inside blobs must be rejected, got {err:?}"
    );
    assert!(
        inside_blobs.join("model.bin").is_file(),
        "rejection must not delete externally managed files"
    );

    // 2. Even if an existing index.json already records an external_path inside `<root>/blobs`,
    // reopening the store must NOT sweep that directory while still sweeping unrelated orphans.
    let unrelated_orphan = dir.path().join("blobs/ext-pack/orphan-v0");
    std::fs::create_dir_all(&unrelated_orphan).expect("mkdir orphan");
    std::fs::write(unrelated_orphan.join("old.bin"), b"old").expect("write old");

    let index_json = serde_json::json!({
        "assets": {
            "ext-pack": {
                "id": "ext-pack",
                "version": "1",
                "format_version": 1,
                "format": "file",
                "sha256": entry.sha256,
                "size_bytes": 14,
                "disk_size_bytes": 14,
                "entry_filename": "model.bin",
                "required_files": ["model.bin"],
                "dir_rel_path": "",
                "external_path": inside_blobs,
            }
        }
    });
    std::fs::write(
        dir.path().join("index.json"),
        serde_json::to_vec_pretty(&index_json).expect("serialize index"),
    )
    .expect("write index");

    let reopened =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("reopen");
    assert!(
        inside_blobs.join("model.bin").is_file(),
        "indexed external_path under blobs must be protected from orphan sweep"
    );
    assert!(
        !unrelated_orphan.exists(),
        "unrelated orphan under blobs should still be swept"
    );
    assert!(reopened.installed_asset("ext-pack").is_some());
}

#[tokio::test]
async fn two_stores_on_same_root_preserve_each_others_records_across_install_and_remove() {
    let bytes_x = b"store-a-asset-x".to_vec();
    let bytes_y = b"store-b-asset-y".to_vec();
    let bytes_z = b"store-a-asset-z".to_vec();
    let bx = bytes_x.clone();
    let by = bytes_y.clone();
    let bz = bytes_z.clone();
    let router = Router::new()
        .route("/x.bin", get(move || async move { bx }))
        .route("/y.bin", get(move || async move { by }))
        .route("/z.bin", get(move || async move { bz }));
    let (base, server) = start_server(router).await;
    let dir = TempDir::new().expect("dir");

    // Both stores open the same root before either writes, so each starts with an empty snapshot.
    let store_a = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("a");
    let store_b = AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("b");

    let mut entry_x = sample_file_entry(base.join("x.bin").expect("u").as_str(), &bytes_x);
    entry_x.id = "asset-x".to_owned();
    let mut entry_y = sample_file_entry(base.join("y.bin").expect("u").as_str(), &bytes_y);
    entry_y.id = "asset-y".to_owned();
    let mut entry_z = sample_file_entry(base.join("z.bin").expect("u").as_str(), &bytes_z);
    entry_z.id = "asset-z".to_owned();

    let inst_x = store_a
        .ensure_entry(&entry_x, None)
        .await
        .expect("install x");
    let inst_y = store_b
        .ensure_entry(&entry_y, None)
        .await
        .expect("install y");

    // Reopening acquires the exclusive sweep lock and loads index.json; both records and dirs
    // must survive.
    let reopened =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("reopen 1");
    assert!(reopened.installed_asset("asset-x").is_some());
    assert!(reopened.installed_asset("asset-y").is_some());
    assert!(inst_x.dir_path().is_dir());
    assert!(inst_y.dir_path().is_dir());

    // Now store_a installs asset-z, and store_b (whose in-memory snapshot lacks asset-z) removes
    // asset-y; both preflight and final removal saves must reload index.json and preserve asset-x
    // and asset-z.
    let inst_z = store_a
        .ensure_entry(&entry_z, None)
        .await
        .expect("install z");
    assert!(
        store_b
            .remove_asset_async("asset-y")
            .await
            .expect("remove y")
    );

    let reopened_after_rm =
        AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("reopen 2");
    assert!(reopened_after_rm.installed_asset("asset-x").is_some());
    assert!(reopened_after_rm.installed_asset("asset-z").is_some());
    assert!(reopened_after_rm.installed_asset("asset-y").is_none());
    assert!(inst_x.dir_path().is_dir());
    assert!(inst_z.dir_path().is_dir());
    assert!(!inst_y.dir_path().exists());

    server.abort();
}
