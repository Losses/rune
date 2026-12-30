use fsio::self_test;
use fsio::{OpenDalConfig, OpenDalObjectStore};
use sync::share::{ConditionalGet, ObjectStore, ObjectTag, StoreError};

#[path = "../src/test_fixtures.rs"]
mod test_fixtures;
use test_fixtures::{S3Fixture, WebDavFixture};

async fn assert_probed_conditional_effects(
    store: &OpenDalObjectStore,
    caps: fsio::ObjectStoreCapabilities,
) {
    let create_key = "devices/probe-outcomes/create";
    if caps.conditional_create {
        store.create(create_key, b"first").await.unwrap();
        assert!(matches!(
            store.create(create_key, b"second").await,
            Err(StoreError::PreconditionFailed)
        ));
        store.delete(create_key).await.unwrap();
    }

    let put_key = "devices/probe-outcomes/put";
    if caps.conditional_put {
        store.put(put_key, b"initial").await.unwrap();
        let fresh = store.get(put_key).await.unwrap().tag;
        store
            .put_if_match(put_key, &fresh, b"updated")
            .await
            .unwrap();
        assert!(matches!(
            store.put_if_match(put_key, &fresh, b"stale").await,
            Err(StoreError::PreconditionFailed)
        ));
        store.delete(put_key).await.unwrap();
    }

    // Share sync confirms the tags its writes returned with a conditional GET: "not modified" for
    // the object's own tag, and the object for any other tag.
    let get_key = "devices/probe-outcomes/get";
    if caps.conditional_get {
        let tag = store.put(get_key, b"current").await.unwrap();
        assert!(matches!(
            store.get_if_none_match(get_key, &tag).await,
            Ok(ConditionalGet::NotModified)
        ));
        assert!(matches!(
            store.get_if_none_match(get_key, &ObjectTag::new("\"another\"")).await,
            Ok(ConditionalGet::Modified(value)) if value.bytes == b"current"
        ));
        store.delete(get_key).await.unwrap();
    }
}

fn webdav_config(server: &WebDavFixture) -> OpenDalConfig {
    OpenDalConfig::WebDav {
        endpoint: server.endpoint.clone(),
        root: "/dav/library/".into(),
        username: "user".into(),
        password: "pass".into(),
    }
}

fn s3_config(server: &S3Fixture) -> OpenDalConfig {
    OpenDalConfig::S3 {
        endpoint: server.endpoint.clone(),
        bucket: "bucket".into(),
        region: "us-east-1".into(),
        root: "/library/".into(),
        access_key_id: "access".into(),
        secret_access_key: "secret".into(),
    }
}

#[tokio::test]
async fn webdav_probe_and_tag_roundtrip() {
    let server = WebDavFixture::start(Vec::new()).await.unwrap();
    let store = OpenDalObjectStore::new(webdav_config(&server)).unwrap();
    let caps = self_test::probe_share_object_store(&store, "devices/test.generation")
        .await
        .unwrap();
    assert!(caps.write_probe);
    assert!(!caps.conditional_create);
    assert!(!caps.conditional_put);
    assert!(caps.conditional_get);
    assert_probed_conditional_effects(&store, caps).await;
    let tag = store
        .put("devices/test.generation/value", b"value")
        .await
        .unwrap();
    let object = store.get("devices/test.generation/value").await.unwrap();
    assert_eq!(object.bytes, b"value");
    assert_eq!(object.tag, tag);
    match store
        .get_if_none_match("devices/test.generation/value", &tag)
        .await
    {
        Ok(ConditionalGet::NotModified) => assert!(caps.conditional_get),
        Ok(ConditionalGet::Modified(value)) => assert_eq!(value.bytes, b"value"),
        Err(_) => assert!(!caps.conditional_get),
    }
    store.delete("devices/test.generation/value").await.unwrap();
    store.delete("devices/test.generation/value").await.unwrap();
}

/// A server, or a cache in front of it, that answers every conditional GET with 304 would keep
/// share sync from seeing that an object changed, so the probe finds no conditional GET there.
#[tokio::test]
async fn webdav_probe_finds_no_conditional_get_where_every_tag_is_answered_not_modified() {
    let server = WebDavFixture::start(Vec::new()).await.unwrap();
    server.answer_not_modified_for_every_tag();
    let store = OpenDalObjectStore::new(webdav_config(&server)).unwrap();
    let caps = self_test::probe_share_object_store(&store, "devices/test.generation")
        .await
        .unwrap();
    assert!(caps.write_probe);
    assert!(!caps.conditional_get);
}

#[tokio::test]
async fn webdav_listing_returns_objects_without_collection_entries() {
    let server = WebDavFixture::start(Vec::new()).await.unwrap();
    let store = OpenDalObjectStore::new(webdav_config(&server)).unwrap();
    store
        .put("devices/owner.generation/seg/value.gz", b"segment")
        .await
        .unwrap();
    assert_eq!(
        store.list_prefix("devices").await.unwrap(),
        ["devices/owner.generation/seg/value.gz"]
    );
}

#[tokio::test]
async fn s3_probe_and_tag_roundtrip() {
    let server = S3Fixture::start(Vec::new()).await.unwrap();
    let store = OpenDalObjectStore::new(s3_config(&server)).unwrap();
    let caps = self_test::probe_share_object_store(&store, "devices/test.generation")
        .await
        .unwrap();
    assert!(caps.write_probe);
    assert!(caps.conditional_get);
    assert_probed_conditional_effects(&store, caps).await;
    let tag = store
        .put("devices/test.generation/value", b"value")
        .await
        .unwrap();
    let object = store.get("devices/test.generation/value").await.unwrap();
    assert_eq!(object.bytes, b"value");
    assert_eq!(object.tag, tag);
    match store
        .get_if_none_match("devices/test.generation/value", &tag)
        .await
    {
        Ok(ConditionalGet::NotModified) => assert!(caps.conditional_get),
        Ok(ConditionalGet::Modified(value)) => assert_eq!(value.bytes, b"value"),
        Err(_) => assert!(!caps.conditional_get),
    }
    store.delete("devices/test.generation/value").await.unwrap();
    store.delete("devices/test.generation/value").await.unwrap();
}

#[tokio::test]
async fn s3_fixture_models_conflicts_paginated_listing_and_latest_overwrite() {
    let server = S3Fixture::start(Vec::new()).await.unwrap();
    server.enable_versioned_overwrites();
    let store = OpenDalObjectStore::new(s3_config(&server)).unwrap();
    let key = "devices/fixture/conditional";
    server.conflict_next_put();
    assert!(matches!(
        store.put(key, b"first").await,
        Err(StoreError::PreconditionFailed)
    ));
    let tag = store.put(key, b"first").await.unwrap();
    server.conflict_next_conditional_put();
    assert!(matches!(
        store.put_if_match(key, &tag, b"conflicted").await,
        Err(StoreError::PreconditionFailed)
    ));
    store.put(key, b"latest").await.unwrap();
    assert_eq!(store.get(key).await.unwrap().bytes, b"latest");
    assert_eq!(
        server.version_count(".rune/sync/devices/fixture/conditional"),
        1
    );

    for index in 0..1001 {
        store
            .put(&format!("devices/paged/{index:04}"), b"item")
            .await
            .unwrap();
    }
    let listed = store.list_prefix("devices/paged").await.unwrap();
    assert_eq!(listed.len(), 1001);
}

/// A server that answers PUT without an ETag, like Apache httpd with mod_dav, still carries the
/// tag in GET, HEAD and PROPFIND responses, so the probe and writes read the tag back instead of
/// failing the whole share.
#[tokio::test]
async fn webdav_probe_and_tag_roundtrip_where_put_omits_etag() {
    let server = WebDavFixture::start(Vec::new()).await.unwrap();
    server.omit_etag_in_put_responses();
    let store = OpenDalObjectStore::new(webdav_config(&server)).unwrap();
    let caps = self_test::probe_share_object_store(&store, "devices/test.generation")
        .await
        .unwrap();
    assert!(caps.write_probe);
    assert!(!caps.conditional_create);
    assert!(!caps.conditional_put);
    assert!(caps.conditional_get);
    assert_probed_conditional_effects(&store, caps).await;
    let tag = store
        .put("devices/test.generation/value", b"value")
        .await
        .unwrap();
    let object = store.get("devices/test.generation/value").await.unwrap();
    assert_eq!(object.bytes, b"value");
    assert_eq!(object.tag, tag);
    match store
        .get_if_none_match("devices/test.generation/value", &tag)
        .await
    {
        Ok(ConditionalGet::NotModified) => assert!(caps.conditional_get),
        Ok(ConditionalGet::Modified(value)) => assert_eq!(value.bytes, b"value"),
        Err(_) => assert!(!caps.conditional_get),
    }
    store.delete("devices/test.generation/value").await.unwrap();
    store.delete("devices/test.generation/value").await.unwrap();
}

#[tokio::test]
async fn webdav_probe_reports_no_conditional_write_capabilities() {
    let server = WebDavFixture::start(Vec::new()).await.unwrap();
    let store = OpenDalObjectStore::new(webdav_config(&server)).unwrap();
    let caps = self_test::probe_share_object_store(&store, "devices/test.generation")
        .await
        .unwrap();
    assert!(caps.write_probe);
    assert!(!caps.conditional_create);
    assert!(!caps.conditional_put);
    assert!(server.write_requests().contains(&"PUT".to_string()));
}

#[tokio::test]
async fn failed_roundtrip_probe_disables_the_share_store() {
    let server = WebDavFixture::start(Vec::new()).await.unwrap();
    server.reject_reads();
    let store = OpenDalObjectStore::new(webdav_config(&server)).unwrap();
    assert!(
        self_test::probe_share_object_store(&store, "devices/test.generation")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn adapter_rejects_keys_outside_object_namespace() {
    let server = WebDavFixture::start(Vec::new()).await.unwrap();
    let store = OpenDalObjectStore::new(webdav_config(&server)).unwrap();
    assert!(matches!(
        store.put("../outside", b"x").await,
        Err(StoreError::Permanent(_))
    ));
    assert!(matches!(
        store.probe("elsewhere/device").await,
        Err(StoreError::Permanent(_))
    ));
}

#[tokio::test]
async fn webdav_list_children_is_non_recursive_and_handles_missing_prefix() {
    let server = WebDavFixture::start(Vec::new()).await.unwrap();
    let store = OpenDalObjectStore::new(webdav_config(&server)).unwrap();

    assert_eq!(
        store.list_children("devices/").await.unwrap(),
        Vec::<String>::new()
    );

    store
        .put("devices/owner.gen1/seg/001.gz", b"seg1")
        .await
        .unwrap();
    store
        .put("devices/owner.gen1/obj/abc", b"obj1")
        .await
        .unwrap();
    store
        .put("devices/owner.gen2/head.0.json", b"head0")
        .await
        .unwrap();

    let children = store.list_children("devices/").await.unwrap();
    assert_eq!(children, vec!["devices/owner.gen1/", "devices/owner.gen2/"]);
}

#[tokio::test]
async fn s3_list_children_is_non_recursive_and_handles_missing_prefix() {
    let server = S3Fixture::start(Vec::new()).await.unwrap();
    let store = OpenDalObjectStore::new(s3_config(&server)).unwrap();

    assert_eq!(
        store.list_children("devices/").await.unwrap(),
        Vec::<String>::new()
    );

    store
        .put("devices/owner.gen1/seg/001.gz", b"seg1")
        .await
        .unwrap();
    store
        .put("devices/owner.gen1/obj/abc", b"obj1")
        .await
        .unwrap();
    store
        .put("devices/owner.gen2/head.0.json", b"head0")
        .await
        .unwrap();

    let children = store.list_children("devices/").await.unwrap();
    assert_eq!(children, vec!["devices/owner.gen1/", "devices/owner.gen2/"]);
}

#[tokio::test]
async fn webdav_and_s3_list_prefix_entries_and_stat_tag_match_get() {
    let dav_server = WebDavFixture::start(Vec::new()).await.unwrap();
    let dav_store = OpenDalObjectStore::new(webdav_config(&dav_server)).unwrap();
    let key = "devices/owner.gen1/head.0.json";
    dav_store.put(key, b"payload-dav").await.unwrap();
    let dav_get = dav_store.get(key).await.unwrap();
    let dav_entries = dav_store
        .list_prefix_entries("devices/owner.gen1/")
        .await
        .unwrap();
    assert_eq!(dav_entries.len(), 1);
    assert_eq!(dav_entries[0].key, key);
    assert_eq!(dav_entries[0].tag.as_ref(), Some(&dav_get.tag));
    assert_eq!(
        dav_store.stat_tag(key).await.unwrap().as_ref(),
        Some(&dav_get.tag)
    );
    assert!(matches!(
        dav_store.stat_tag("devices/owner.gen1/missing.json").await,
        Err(StoreError::NotFound)
    ));

    let s3_server = S3Fixture::start(Vec::new()).await.unwrap();
    let s3_store = OpenDalObjectStore::new(s3_config(&s3_server)).unwrap();
    s3_store.put(key, b"payload-s3").await.unwrap();
    let s3_get = s3_store.get(key).await.unwrap();
    let s3_entries = s3_store
        .list_prefix_entries("devices/owner.gen1/")
        .await
        .unwrap();
    assert_eq!(s3_entries.len(), 1);
    assert_eq!(s3_entries[0].key, key);
    assert_eq!(s3_entries[0].tag.as_ref(), Some(&s3_get.tag));
    assert_eq!(
        s3_store.stat_tag(key).await.unwrap().as_ref(),
        Some(&s3_get.tag)
    );
    assert!(matches!(
        s3_store.stat_tag("devices/owner.gen1/missing.json").await,
        Err(StoreError::NotFound)
    ));
}

#[tokio::test]
async fn probe_reports_etag_capabilities_and_rejects_weak_or_constant_size_etags() {
    let normal_dav = WebDavFixture::start(Vec::new()).await.unwrap();
    let normal_store = OpenDalObjectStore::new(webdav_config(&normal_dav)).unwrap();
    let normal_caps = normal_store.probe("devices/test.generation").await.unwrap();
    assert!(normal_caps.list_etag);
    assert!(normal_caps.stat_etag);

    let normal_s3 = S3Fixture::start(Vec::new()).await.unwrap();
    let s3_store = OpenDalObjectStore::new(s3_config(&normal_s3)).unwrap();
    let s3_caps = s3_store.probe("devices/test.generation").await.unwrap();
    assert!(s3_caps.list_etag);
    assert!(s3_caps.stat_etag);

    let weak_dav = WebDavFixture::start(Vec::new()).await.unwrap();
    weak_dav.emit_weak_etags();
    let weak_store = OpenDalObjectStore::new(webdav_config(&weak_dav)).unwrap();
    let weak_caps = weak_store.probe("devices/test.generation").await.unwrap();
    assert!(!weak_caps.list_etag);
    assert!(!weak_caps.stat_etag);

    let const_dav = WebDavFixture::start(Vec::new()).await.unwrap();
    const_dav.emit_constant_size_etags();
    let const_store = OpenDalObjectStore::new(webdav_config(&const_dav)).unwrap();
    let const_caps = const_store.probe("devices/test.generation").await.unwrap();
    assert!(!const_caps.list_etag);
    assert!(!const_caps.stat_etag);
}
