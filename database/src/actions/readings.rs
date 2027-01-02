//! Keep how the names of artists and albums are read, for the letter they are listed under and
//! their order.
//!
//! The rows are local to the device and made from the names and tags it has. Pages only read
//! them, so the Japanese dictionary is never used while one loads.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{LazyLock, Mutex, PoisonError},
};

use anyhow::{Context, Result};
use metadata::artist::split_artists;
use name_reading::{
    Evidence, Language, Reading, contains_kana, contains_kanji, current_rules_version,
    current_rules_version_and_generation, dictionary_generation, read_name,
};
use rayon::prelude::*;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, ExprTrait, QueryFilter,
    QueryOrder, QuerySelect, Set, TransactionTrait,
    sea_query::{
        Alias, Expr, OnConflict, Query, SelectStatement, UnionType,
        extension::sqlite::SqliteBinOper,
    },
};
use tokio::task::spawn_blocking;

use crate::entities::{
    audio_artists, collection_readings, media_files,
    music_metadata::{audio, credits, discs},
    source_tags, track_album_sources,
};

use super::{
    browse::Kind,
    resolved_metadata::{column, ensure_tracks_current, queries::field},
    utils::{background_compute_pool, generate_group_name},
};

/// Names, or files, looked up by one query.
const LOOKUP_BATCH: usize = 400;
/// Rows written by one statement.
const WRITE_BATCH: usize = 256;
/// Letters `name_letter` remembers before it starts again.
const REMEMBERED_LETTERS: usize = 20_000;

#[derive(Default)]
struct ReadingKeyCache {
    generation: u64,
    entries: HashMap<String, (String, String)>,
}

static READING_KEYS: LazyLock<Mutex<ReadingKeyCache>> = LazyLock::new(Default::default);

/// Drop cached single-name readings and advance the cache generation so stale concurrent
/// computations cannot be written back after a dictionary reload.
pub fn clear_reading_cache() {
    let mut cache = READING_KEYS.lock().unwrap_or_else(PoisonError::into_inner);
    cache.generation = cache.generation.wrapping_add(1);
    cache.entries.clear();
}

/// The tags that say how a name is read, as `metadata::reader::legacy_tags` names them.
const TITLE: &str = "track_title";
const ARTIST: &str = "artist";
const ARTIST_SORT: &str = "sort_artist";
const ALBUM_SORT: &str = "sort_album";
const LANGUAGE: &str = "language";
const SCRIPT: &str = "script";

/// Read every name again and save what changed. Returns how many rows were added, changed or
/// removed.
pub async fn refresh_readings(db: &DatabaseConnection) -> Result<u64> {
    refresh_readings_with_hook(db, |_| {}).await
}

async fn refresh_readings_with_hook<F>(db: &DatabaseConnection, mut on_after_read: F) -> Result<u64>
where
    F: FnMut(u8),
{
    ensure_tracks_current(db).await?;
    // Capture the dictionary generation before reading names and verify it stayed unchanged
    // when capturing `(rules_version, gen_after)` afterwards so:
    // 1. A mid-refresh dictionary switch never stamps pre-switch readings with a post-switch
    //    rules version;
    // 2. Any lazy load (or fallback) triggered by `read_names` is reflected in `rules_version`
    //    without forcing ASCII-only libraries to load IPADIC;
    // 3. `save()` always stamps the pre-commit `rules_version` rather than a later switch.
    let mut attempts = 0u8;
    let (rules_version, pending) = loop {
        let gen_before = dictionary_generation();
        // An album follows its artists, so they go first.
        let mut artist_languages = HashMap::new();
        let mut pending = Vec::with_capacity(2);
        for kind in [Kind::Artist, Kind::Album] {
            let readings = read_names(db, kind, &mut artist_languages).await?;
            pending.push((kind, readings));
        }
        on_after_read(attempts);
        let (rules_version, gen_after) = current_rules_version_and_generation();
        if gen_after == gen_before {
            break (rules_version, pending);
        }
        attempts += 1;
        if attempts >= 2 {
            // Dictionary is actively switching; discard this torn batch so previously stored rows
            // remain outdated and trigger a clean recompute once the switch settles.
            return Ok(0);
        }
    };
    let txn = db.begin().await?;
    let mut changed = 0;
    for (kind, readings) in pending {
        changed += save(&txn, kind, readings, rules_version).await?;
    }
    txn.commit().await?;
    Ok(changed)
}

/// Whether a name that needs a row has none made by the current rules.
pub async fn readings_outdated(db: &DatabaseConnection) -> Result<bool> {
    use collection_readings::Column as R;
    ensure_tracks_current(db).await?;
    let rules_version = current_rules_version();
    for kind in [Kind::Artist, Kind::Album] {
        let current = Query::select()
            .expr(Expr::val(1))
            .from(collection_readings::Entity)
            .and_where(R::Kind.eq(kind.label()))
            .and_where(column(R::SourceUuid).eq(field("names", "id")))
            .and_where(R::RulesVersion.eq(rules_version))
            .to_owned();
        let missing = db
            .query_one(
                Query::select()
                    .expr(Expr::val(1))
                    .from_subquery(kind.identities(), "names")
                    .and_where(needs_row())
                    .and_where(Expr::not_exists(current))
                    .limit(1),
            )
            .await?;
        if missing.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The letter and sort key of a name when there is nothing but the name to go by, as in the
/// lists of a streaming service.
pub fn name_reading_key(name: &str) -> (String, String) {
    if name.is_ascii() {
        return (generate_group_name(name), name.to_ascii_lowercase());
    }
    for attempt in 0..2 {
        let (gen_before, known) = {
            let cache = READING_KEYS.lock().unwrap_or_else(PoisonError::into_inner);
            (cache.generation, cache.entries.get(name).cloned())
        };
        if let Some(key) = known {
            return key;
        }
        let reading = read_name(name, &Evidence::default());
        let key = (reading.group, reading.sort_key);
        let mut cache = READING_KEYS.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.generation == gen_before {
            if cache.entries.len() >= REMEMBERED_LETTERS {
                cache.entries.clear();
            }
            cache.entries.insert(name.to_owned(), key.clone());
            return key;
        }
        if attempt == 1 {
            return key;
        }
    }
    unreachable!()
}

/// The letter a name is listed under when there is nothing but the name to go by, as in the
/// lists of a streaming service.
pub fn name_letter(name: &str) -> String {
    name_reading_key(name).0
}

/// Whether the name has a character outside ASCII. Any other name is its own sort key, and its
/// saved letter is right.
fn needs_row() -> Expr {
    field("names", "name").binary(SqliteBinOper::Glob, Expr::val("*[^ -~]*"))
}

/// Read the names of `kind` by the id of their artist or album.
///
/// `artist_languages` has the language of the artists of each file. Reading the artists fills
/// it, and reading the albums uses it.
async fn read_names(
    db: &DatabaseConnection,
    kind: Kind,
    artist_languages: &mut HashMap<i32, Language>,
) -> Result<HashMap<String, Reading>> {
    let rows = db
        .query_all(
            Query::select()
                .columns(["id", "name"].map(Alias::new))
                .from_subquery(kind.identities(), "names")
                .and_where(needs_row()),
        )
        .await?;
    let names = rows
        .iter()
        .map(|row| Ok((row.try_get("", "id")?, row.try_get("", "name")?)))
        .collect::<Result<Vec<(String, String)>>>()?;

    let mut readings = HashMap::with_capacity(names.len());
    for names in names.chunks(LOOKUP_BATCH) {
        // Nothing but the name matters to the other scripts.
        let asked: Vec<&str> = names
            .iter()
            .filter(|(_, name)| contains_kanji(name) || contains_kana(name))
            .map(|(id, _)| id.as_str())
            .collect();
        let files = files_of(db, kind, &asked).await?;
        let tags = tags_of(db, files.values().flatten().copied().collect()).await?;
        let questions: Vec<(String, String, Evidence)> = names
            .iter()
            .map(|(id, name)| {
                let files = files.get(id).map_or(&[][..], Vec::as_slice);
                let evidence = match kind {
                    Kind::Artist => artist_evidence(name, files, &tags),
                    Kind::Album => album_evidence(files, &tags, artist_languages),
                };
                (id.clone(), name.clone(), evidence)
            })
            .collect();
        let answers = spawn_blocking(move || {
            background_compute_pool().install(|| {
                questions
                    .into_par_iter()
                    .map(|(id, name, evidence)| (id, read_name(&name, &evidence)))
                    .collect::<Vec<_>>()
            })
        })
        .await
        .context("Reading names failed")?;

        for (id, reading) in answers {
            if matches!(kind, Kind::Artist)
                && let Some(language) = reading.language
            {
                for &file in files.get(&id).into_iter().flatten() {
                    let known = artist_languages.entry(file).or_insert(language);
                    // One Japanese artist is enough for a song by several.
                    if language == Language::Japanese {
                        *known = language;
                    }
                }
            }
            readings.insert(id, reading);
        }
    }
    Ok(readings)
}

/// The files of each artist or album of `ids`.
async fn files_of(
    db: &DatabaseConnection,
    kind: Kind,
    ids: &[&str],
) -> Result<HashMap<String, Vec<i32>>> {
    let mut files: HashMap<String, Vec<i32>> = HashMap::new();
    if ids.is_empty() {
        return Ok(files);
    }
    for row in db.query_all(&files_query(kind, ids)).await? {
        files
            .entry(row.try_get("", "owner")?)
            .or_default()
            .push(row.try_get("", "file_id")?);
    }
    Ok(files)
}

fn files_query(kind: Kind, ids: &[&str]) -> SelectStatement {
    use media_files::Column as F;
    let ids = || ids.iter().copied();
    match kind {
        Kind::Artist => {
            use audio_artists::Column as L;
            use credits::Column as C;
            // An artist known by a MusicBrainz ID is linked by its credits only.
            let credited = Query::select()
                .expr_as(column(C::ArtistId), "owner")
                .expr_as(column(C::FileId), "file_id")
                .from(credits::Entity)
                .and_where(C::ArtistId.is_in(ids()))
                .and_where(C::Scope.eq(2))
                .and_where(C::Role.eq("Primary Artist"))
                .to_owned();
            Query::select()
                .expr_as(column(L::ArtistUuid), "owner")
                .expr_as(column(F::Id), "file_id")
                .from(audio_artists::Entity)
                .inner_join(
                    media_files::Entity,
                    column(F::SourceUuid).eq(column(L::TrackUuid)),
                )
                .and_where(L::ArtistUuid.is_in(ids()))
                .union(UnionType::Distinct, credited)
                .to_owned()
        }
        Kind::Album => {
            use audio::Column as A;
            use discs::Column as D;
            use track_album_sources::Column as L;
            let assigned = Query::select()
                .expr_as(column(L::AlbumUuid), "owner")
                .expr_as(column(F::Id), "file_id")
                .from(track_album_sources::Entity)
                .inner_join(
                    media_files::Entity,
                    column(F::SourceUuid).eq(column(L::TrackUuid)),
                )
                .and_where(L::AlbumUuid.is_in(ids()))
                .to_owned();
            Query::select()
                .expr_as(column(D::AlbumId), "owner")
                .expr_as(column(A::FileId), "file_id")
                .from(discs::Entity)
                .inner_join(audio::Entity, column(A::DiscId).eq(column(D::Id)))
                .and_where(D::AlbumId.is_in(ids()))
                .union(UnionType::Distinct, assigned)
                .to_owned()
        }
    }
}

/// What the tags of one file say about the names on it.
#[derive(Default)]
struct FileTags {
    /// Whether the title has kana. `None` without a title.
    kana_title: Option<bool>,
    artists: Vec<String>,
    artist_sorts: Vec<String>,
    album_sort: Option<String>,
    languages: Vec<String>,
}

async fn tags_of(db: &DatabaseConnection, files: BTreeSet<i32>) -> Result<HashMap<i32, FileTags>> {
    use source_tags::Column as T;
    let files: Vec<i32> = files.into_iter().collect();
    let mut found: HashMap<i32, FileTags> = HashMap::new();
    for files in files.chunks(LOOKUP_BATCH) {
        let rows = source_tags::Entity::find()
            .select_only()
            .columns([T::FileId, T::MetaKey, T::MetaValue])
            .filter(T::FileId.is_in(files.iter().copied()))
            .filter(T::MetaKey.is_in([TITLE, ARTIST, ARTIST_SORT, ALBUM_SORT, LANGUAGE, SCRIPT]))
            .order_by_asc(T::FileId)
            .order_by_asc(T::Position)
            .into_tuple::<(i32, String, String)>()
            .all(db)
            .await?;
        for (file, key, value) in rows {
            let tags = found.entry(file).or_default();
            match key.as_str() {
                TITLE => tags.kana_title = Some(contains_kana(&value)),
                ARTIST => tags.artists.push(value),
                ARTIST_SORT => tags.artist_sorts.push(value),
                ALBUM_SORT => tags.album_sort = Some(value),
                _ => tags.languages.push(value),
            }
        }
    }
    Ok(found)
}

fn artist_evidence(name: &str, files: &[i32], tags: &HashMap<i32, FileTags>) -> Evidence {
    let mut evidence = shared_evidence(files, tags);
    evidence.sort_tags = files
        .iter()
        .filter_map(|file| artist_sort(name, tags.get(file)?))
        .collect();
    evidence
}

/// The sort tag of one artist of a file. Only if the file has one for each of its artists, or
/// there is no telling whose it is.
fn artist_sort(name: &str, tags: &FileTags) -> Option<String> {
    // A sort tag is never split: "Utada, Hikaru" is one name.
    let artists: Vec<String> = tags
        .artists
        .iter()
        .flat_map(|artist| split_artists(artist))
        .collect();
    if artists.len() != tags.artist_sorts.len() {
        return None;
    }
    let place = match artists.len() {
        1 => 0,
        _ => {
            let name = name.to_lowercase();
            artists
                .iter()
                .position(|artist| artist.to_lowercase() == name)?
        }
    };
    tags.artist_sorts.get(place).cloned()
}

fn album_evidence(
    files: &[i32],
    tags: &HashMap<i32, FileTags>,
    artist_languages: &HashMap<i32, Language>,
) -> Evidence {
    let mut evidence = shared_evidence(files, tags);
    evidence.sort_tags = files
        .iter()
        .filter_map(|file| tags.get(file)?.album_sort.clone())
        .collect();
    let (mut japanese, mut chinese) = (0usize, 0usize);
    for file in files {
        match artist_languages.get(file) {
            Some(Language::Japanese) => japanese += 1,
            Some(Language::Chinese) => chinese += 1,
            None => {}
        }
    }
    evidence.artist = if japanese > chinese {
        Some(Language::Japanese)
    } else if chinese > japanese {
        Some(Language::Chinese)
    } else {
        None
    };
    evidence
}

fn shared_evidence(files: &[i32], tags: &HashMap<i32, FileTags>) -> Evidence {
    let mut evidence = Evidence::default();
    for tags in files.iter().filter_map(|file| tags.get(file)) {
        if let Some(kana) = tags.kana_title {
            evidence.titles += 1;
            evidence.kana_titles += usize::from(kana);
        }
        evidence.languages.extend(tags.languages.iter().cloned());
    }
    evidence
}

/// Make the rows of `kind` match `readings`, and return how many that changed.
async fn save(
    db: &impl ConnectionTrait,
    kind: Kind,
    readings: HashMap<String, Reading>,
    rules_version: i32,
) -> Result<u64> {
    use collection_readings::Column as R;
    let mut saved: HashMap<String, collection_readings::Model> =
        collection_readings::Entity::find()
            .filter(R::Kind.eq(kind.label()))
            .all(db)
            .await?
            .into_iter()
            .map(|row| (row.source_uuid.clone(), row))
            .collect();
    let mut changed = Vec::new();
    for (id, reading) in readings {
        let same = saved.remove(&id).is_some_and(|row| {
            row.group == reading.group
                && row.sort_key == reading.sort_key
                && row.rules_version == rules_version
        });
        if !same {
            changed.push(collection_readings::ActiveModel {
                kind: Set(kind.label().to_owned()),
                source_uuid: Set(id),
                group: Set(reading.group),
                sort_key: Set(reading.sort_key),
                rules_version: Set(rules_version),
            });
        }
    }
    // What is left has no name any more.
    let gone: Vec<String> = saved.into_keys().collect();
    let count = changed.len() + gone.len();

    for rows in changed.chunks(WRITE_BATCH) {
        collection_readings::Entity::insert_many(rows.iter().cloned())
            .on_conflict(
                OnConflict::columns([R::Kind, R::SourceUuid])
                    .update_columns([R::Group, R::SortKey, R::RulesVersion])
                    .to_owned(),
            )
            .exec_without_returning(db)
            .await?;
    }
    for ids in gone.chunks(WRITE_BATCH) {
        collection_readings::Entity::delete_many()
            .filter(R::Kind.eq(kind.label()))
            .filter(R::SourceUuid.is_in(ids.iter().map(String::as_str)))
            .exec(db)
            .await?;
    }
    Ok(count as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    static READING_CACHE_TEST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    #[test]
    fn a_name_alone_gives_its_letter() {
        let _lock = READING_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (name, letter) in [
            ("宇多田ヒカル", "U"),
            ("椎名林檎", "S"),
            ("周杰伦", "Z"),
            ("Aurora", "A"),
            ("99", "#"),
        ] {
            assert_eq!(name_letter(name), letter, "{name}");
            // The second time it is remembered.
            assert_eq!(name_letter(name), letter, "{name}");
        }
    }

    #[test]
    fn clear_reading_cache_removes_cached_entries() {
        let _lock = READING_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _ = name_reading_key("宇多田ヒカル");
        assert!(
            !READING_KEYS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entries
                .is_empty()
        );
        let before = READING_KEYS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .generation;
        clear_reading_cache();
        let cache = READING_KEYS.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(cache.entries.is_empty());
        assert_eq!(cache.generation, before.wrapping_add(1));
    }

    #[tokio::test]
    async fn refresh_readings_discards_torn_batch_and_retries_deterministically() -> Result<()> {
        use migration::catalog_identity::{self, ParentKind};
        use name_reading::{
            DictionarySource, active_dictionary_source, build_test_dictionary_dir,
            set_external_dictionary_dir,
        };
        use sea_orm::sea_query::OnConflict;
        use tempfile::TempDir;
        use uuid::Uuid;

        struct ExternalDictGuard;
        impl Drop for ExternalDictGuard {
            fn drop(&mut self) {
                set_external_dictionary_dir(None);
            }
        }

        let _lock = READING_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _guard = ExternalDictGuard;
        set_external_dictionary_dir(None);

        let db = crate::test_fixtures::fixtures::memory_database(Uuid::new_v4()).await?;
        let artist_name = "椎名";
        let id = catalog_identity::parent(ParentKind::Artist, artist_name);
        crate::entities::portable_artists::Entity::insert(
            crate::entities::portable_artists::ActiveModel {
                source_uuid: Set(id.to_string()),
                name: Set(artist_name.to_owned()),
                group: Set(generate_group_name(artist_name)),
                ..Default::default()
            },
        )
        .on_conflict(
            OnConflict::column(crate::entities::portable_artists::Column::SourceUuid)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(&db)
        .await?;

        // 1. Generation changes on every attempt -> both attempts see mismatch, batch discarded.
        let mut observed_attempts = Vec::new();
        let changed = refresh_readings_with_hook(&db, |attempt| {
            observed_attempts.push(attempt);
            set_external_dictionary_dir(None);
        })
        .await?;
        assert_eq!(observed_attempts, vec![0, 1]);
        assert_eq!(changed, 0);
        assert!(
            collection_readings::Entity::find()
                .all(&db)
                .await?
                .is_empty()
        );
        assert!(readings_outdated(&db).await?);

        // 2. Single switch to a real external dictionary on attempt 0 -> retries on attempt 1
        // and commits every row under the real external dictionary rules version.
        let ext_root = TempDir::new()?;
        build_test_dictionary_dir(ext_root.path(), "シイナガワ").expect("build test dict");
        let ext_dict = ext_root.path().join("dict");
        let mut single_attempts = Vec::new();
        let changed = refresh_readings_with_hook(&db, |attempt| {
            single_attempts.push(attempt);
            if attempt == 0 {
                set_external_dictionary_dir(Some(ext_dict.clone()));
            }
        })
        .await?;
        assert_eq!(single_attempts, vec![0, 1]);
        assert_eq!(changed, 1);
        assert_eq!(
            active_dictionary_source(),
            Some(DictionarySource::External(ext_dict))
        );
        let ext_ver = current_rules_version();
        assert!(ext_ver >= 1000);
        let rows = collection_readings::Entity::find().all(&db).await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].rules_version, ext_ver);
        assert!(!readings_outdated(&db).await?);

        Ok(())
    }

    #[test]
    fn sort_tags_are_paired_with_the_artists_of_the_file() {
        let tags = |artists: &[&str], sorts: &[&str]| FileTags {
            artists: artists.iter().map(|name| (*name).to_owned()).collect(),
            artist_sorts: sorts.iter().map(|name| (*name).to_owned()).collect(),
            ..Default::default()
        };
        let utada = |tags: &FileTags| artist_sort("宇多田ヒカル", tags);

        let one = tags(&["宇多田ヒカル"], &["Utada, Hikaru"]);
        assert_eq!(utada(&one).as_deref(), Some("Utada, Hikaru"));
        let two = tags(&["椎名林檎", "宇多田ヒカル"], &["Shiina", "Utada"]);
        assert_eq!(utada(&two).as_deref(), Some("Utada"));
        let joined = tags(&["椎名林檎 & 宇多田ヒカル"], &["Aaa"]);
        assert_eq!(utada(&joined), None);
        assert_eq!(utada(&tags(&["宇多田ヒカル"], &[])), None);
    }
}
