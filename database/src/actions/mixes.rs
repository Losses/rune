use crate::actions::artist_page::{artist_section_files, artist_track_files};
use crate::actions::resolved_metadata::queries::verified_audio;
use crate::actions::search::{add_term, remove_term};
use crate::error::ExpectedError;
use crate::mix_operator::{
    ArtistSection, MixOperator, TagKind, ToneAxis, ToneMode, UnknownOperator, is_valid_station_slug,
};
use crate::sync::{
    SeaOrmSyncStore,
    bindings::apply,
    model::{Collection, MixClauseMap, ObjectKey, author_source_on},
};
use ::playback::PlaybackMode;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use async_trait::async_trait;
use migration::{ExprTrait, Func, IntoCondition, SimpleExpr};
use sea_orm::entity::prelude::*;
use sea_orm::{
    ColumnTrait, DatabaseTransaction, EntityTrait, JoinType, Order, QueryFilter, QueryOrder,
    QuerySelect, QueryTrait, Set, TransactionTrait,
    sea_query::{BinOper, Condition, Expr, LikeExpr, Query, SelectStatement, UnionType},
};

use crate::actions::analysis::{
    current_analysis_condition, get_analyze_count, get_percentile_analysis_result,
};
use crate::connection::{MainDbConnection, RecommendationDbConnection};
use crate::entities::{
    audio_artists, genres, media_analysis, media_analysis_semantic_tone, media_file_fingerprint,
    media_file_genres, media_file_likes, media_file_playlists, media_file_stats, media_files,
    mix_queries, mixes, playlists, track_album_sources,
};

use super::resolved_metadata::{column, nocase};
use crate::entities::music_metadata::{
    audio as catalog_audio, audio as verified, credits, discs, recording_credits, release_tracks,
    track_assets, values as catalog_values,
};

use super::collection::{CollectionQuery, CollectionQueryListMode, CollectionQueryType};
use super::recommendation::get_recommendation_by_parameter;
use super::roaming::{
    RoamingEngine, RoamingOptions, has_current_semantic_tone_analysis, roam_from_anchor,
};
use super::semantic_tone::current_semantic_tone_condition;
use super::utils::CollectionDefinition;
use semantic_tone::dsl::SEMANTIC_TONE_CHANNELS;
use std::cmp;
use std::collections;
use sync::protocol;
use sync_orm::causal_store;

/// Reserved built-in mix group name for Rune-provided mixes and semantic stations.
pub const BUILTIN_MIX_GROUP: &str = "\u{200B}Rune";

/// Minimum number of verified analyzed tracks scoring at or above a station's canonical
/// threshold required for that built-in semantic station to be shown when sparse-station
/// suppression is turned on.
pub const BUILTIN_STATION_MIN_TRACKS: usize = 10;

/// Visibility and ordering preferences for built-in mixes in the Mix panel.
///
/// This is a pure presentation/visibility filter: toggling any field never mutates or deletes
/// rows in SQLite, preserving CRDT sync and backward compatibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixVisibilityOptions {
    /// Show the 13 built-in semantic stations.
    pub show_semantic_stations: bool,
    /// Show the legacy acoustic percentile mixes (`Mix 1`..`Mix 9`).
    pub show_legacy_acoustic_mixes: bool,
    /// Hide any built-in semantic station with fewer than [`BUILTIN_STATION_MIN_TRACKS`]
    /// matching analyzed tracks (so unanalyzed libraries show zero empty stations).
    pub hide_sparse_stations: bool,
}

impl Default for MixVisibilityOptions {
    fn default() -> Self {
        Self {
            show_semantic_stations: true,
            show_legacy_acoustic_mixes: true,
            hide_sparse_stations: true,
        }
    }
}

/// Deterministic UUIDv5 for a built-in semantic station slug so peers upgrading independently
/// converge on the same CRDT `ObjectKey` without creating duplicates.
pub fn builtin_station_source_uuid(slug: &str) -> String {
    let key = format!("rune.builtin.station.{}", slug.trim().to_ascii_lowercase());
    Uuid::new_v5(&Uuid::NAMESPACE_OID, key.as_bytes()).to_string()
}

/// Stored built-in mix name for a canonical semantic station slug (e.g. `"\u{200B}Morning"`).
pub fn builtin_station_mix_name(slug: &str) -> Option<String> {
    let key = slug.trim().to_ascii_lowercase();
    SEMANTIC_TONE_CHANNELS
        .iter()
        .find(|spec| spec.slug == key)
        .map(|spec| format!("\u{200B}{}", spec.display_name))
}

/// Canonical query clauses for a built-in semantic station.
pub fn builtin_station_queries(slug: &str) -> Vec<(String, String)> {
    vec![
        ("lib::all".to_owned(), "true".to_owned()),
        ("pipe::limit".to_owned(), "50".to_owned()),
        ("pipe::station".to_owned(), slug.trim().to_ascii_lowercase()),
    ]
}

/// Returns the canonical station slug if `name` is one of the 13 built-in semantic station names.
pub fn builtin_station_slug_from_mix_name(name: &str) -> Option<&'static str> {
    let stripped = name.strip_prefix('\u{200B}')?;
    SEMANTIC_TONE_CHANNELS
        .iter()
        .find(|spec| spec.display_name == stripped || spec.slug.eq_ignore_ascii_case(stripped))
        .map(|spec| spec.slug)
}

/// Returns `true` if `name` is one of the legacy acoustic percentile mixes (`\u{200B}Mix 1..9`).
pub fn is_legacy_acoustic_mix_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("\u{200B}Mix ") else {
        return false;
    };
    matches!(rest.parse::<u8>(), Ok(1..=9))
}

/// Maps a 24-hour local clock hour (`0..=23`) to the current time-of-day station slug.
///
/// - `05:00..=10:59` -> `"morning"`
/// - `11:00..=16:59` -> `"daytime"`
/// - `17:00..=20:59` -> `"evening"`
/// - `21:00..=23:59` -> `"night"`
/// - `00:00..=04:59` -> `"midnight"`
pub fn time_of_day_station_slug(local_hour: u32) -> &'static str {
    match local_hour % 24 {
        5..=10 => "morning",
        11..=16 => "daytime",
        17..=20 => "evening",
        21..=23 => "night",
        _ => "midnight",
    }
}

/// Counts how many verified, current-version analyzed tracks match each of the 13 canonical
/// semantic stations at or above each station's canonical score threshold.
pub async fn count_station_matching_tracks(
    main_db: &MainDbConnection,
) -> Result<HashMap<&'static str, usize>> {
    let mut counts: HashMap<&'static str, usize> = SEMANTIC_TONE_CHANNELS
        .iter()
        .map(|spec| (spec.slug, 0usize))
        .collect();

    let mut query = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_semantic_tone_condition())
        .select_only();

    for spec in &SEMANTIC_TONE_CHANNELS {
        query = query.expr_as(
            Expr::cust_with_values(
                format!(
                    "COALESCE(SUM(CASE WHEN json_valid(\"media_analysis_semantic_tone\".\"channels_json\") AND COALESCE(CAST(json_extract(\"media_analysis_semantic_tone\".\"channels_json\", '$.{}') AS REAL), 0.0) >= ? THEN 1 ELSE 0 END), 0)",
                    spec.slug
                ),
                [sea_orm::Value::from(spec.threshold)],
            ),
            spec.slug,
        );
    }

    let stmt = query.build(main_db.get_database_backend());
    if let Some(row) = main_db.query_one_raw(stmt).await? {
        for spec in &SEMANTIC_TONE_CHANNELS {
            let count: i64 = row.try_get("", spec.slug).unwrap_or(0);
            counts.insert(spec.slug, usize::try_from(count).unwrap_or(0));
        }
    }
    Ok(counts)
}

fn is_builtin_station(mix: &mixes::Model) -> Option<&'static str> {
    if mix.group != BUILTIN_MIX_GROUP {
        return None;
    }
    builtin_station_slug_from_mix_name(&mix.name)
}

fn is_legacy_acoustic_mix(mix: &mixes::Model) -> bool {
    mix.group == BUILTIN_MIX_GROUP && is_legacy_acoustic_mix_name(&mix.name)
}

fn should_show_mix(
    mix: &mixes::Model,
    options: MixVisibilityOptions,
    station_counts: &HashMap<&'static str, usize>,
) -> bool {
    if let Some(slug) = is_builtin_station(mix) {
        if !options.show_semantic_stations {
            return false;
        }
        if options.hide_sparse_stations
            && station_counts.get(slug).copied().unwrap_or(0) < BUILTIN_STATION_MIN_TRACKS
        {
            return false;
        }
        return true;
    }
    if is_legacy_acoustic_mix(mix) {
        return options.show_legacy_acoustic_mixes;
    }
    true
}

/// Applies built-in mix visibility filtering and promotes the current local time-of-day
/// semantic station to the top of the semantic stations list.
pub fn filter_and_order_mixes(
    items: Vec<mixes::Model>,
    options: MixVisibilityOptions,
    station_counts: &HashMap<&'static str, usize>,
    local_hour: u32,
) -> Vec<mixes::Model> {
    let visible: Vec<mixes::Model> = items
        .into_iter()
        .filter(|mix| should_show_mix(mix, options, station_counts))
        .collect();

    let current_tod = time_of_day_station_slug(local_hour);

    let mut liked_and_leading: Vec<mixes::Model> = Vec::new();
    let mut stations: Vec<(&'static str, mixes::Model)> = Vec::new();
    let mut legacy_mixes: Vec<mixes::Model> = Vec::new();
    let mut other_mixes: Vec<mixes::Model> = Vec::new();

    for mix in visible {
        if mix.group == BUILTIN_MIX_GROUP && mix.name == "\u{200B}Liked" {
            liked_and_leading.push(mix);
        } else if let Some(slug) = is_builtin_station(&mix) {
            stations.push((slug, mix));
        } else if is_legacy_acoustic_mix(&mix) {
            legacy_mixes.push(mix);
        } else {
            other_mixes.push(mix);
        }
    }

    // Order visible semantic stations with the current time-of-day station promoted to the front,
    // followed by the remaining stations in canonical SEMANTIC_TONE_CHANNELS order.
    let canonical_rank = |slug: &str| -> usize {
        if slug == current_tod {
            0
        } else {
            SEMANTIC_TONE_CHANNELS
                .iter()
                .position(|spec| spec.slug == slug)
                .map_or(usize::MAX, |idx| idx + 1)
        }
    };
    stations.sort_by_key(|(slug, _)| canonical_rank(slug));

    let mut ordered = Vec::with_capacity(
        liked_and_leading.len() + stations.len() + legacy_mixes.len() + other_mixes.len(),
    );
    ordered.extend(liked_and_leading);
    ordered.extend(stations.into_iter().map(|(_, mix)| mix));
    ordered.extend(legacy_mixes);
    ordered.extend(other_mixes);
    ordered
}

/// Computes per-group mix counts after applying built-in visibility filtering.
pub async fn visible_mix_group_summaries(
    main_db: &MainDbConnection,
    options: MixVisibilityOptions,
) -> Result<Vec<(String, i64)>> {
    let all_mixes = mixes::Entity::find().all(main_db).await?;
    let station_counts = if options.show_semantic_stations && options.hide_sparse_stations {
        count_station_matching_tracks(main_db).await?
    } else {
        HashMap::new()
    };

    let mut counts_by_group: HashMap<String, i64> = HashMap::new();
    for mix in all_mixes {
        if should_show_mix(&mix, options, &station_counts) {
            *counts_by_group.entry(mix.group).or_insert(0) += 1;
        }
    }

    let mut summaries: Vec<(String, i64)> = counts_by_group.into_iter().collect();
    summaries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(summaries)
}

impl CollectionDefinition for mixes::Entity {
    fn group_column() -> Self::Column {
        mixes::Column::Group
    }

    fn id_column() -> Self::Column {
        mixes::Column::Id
    }
}

pub async fn get_mixes_groups(
    db: &DatabaseConnection,
    groups: Vec<String>,
) -> Result<Vec<(String, Vec<(mixes::Model, HashSet<i32>)>)>> {
    let entities: Vec<mixes::Model> = mixes::Entity::find()
        .filter(mixes::Column::Group.is_in(groups.clone()))
        .all(db)
        .await?;

    let mut grouped_entities: HashMap<String, Vec<mixes::Model>> = HashMap::new();
    for entity in entities {
        grouped_entities
            .entry(entity.group.clone())
            .or_default()
            .push(entity);
    }

    let result = groups
        .into_iter()
        .map(|group| {
            let entities_in_group = grouped_entities
                .remove(&group)
                .unwrap_or_default()
                .into_iter()
                .map(|x| (x, HashSet::new()))
                .collect();
            (group, entities_in_group)
        })
        .collect();

    Ok(result)
}

#[async_trait]
impl CollectionQuery for mixes::Model {
    fn collection_type() -> CollectionQueryType {
        CollectionQueryType::Mix
    }

    async fn query_builder(main_db: &MainDbConnection, id: i32) -> Result<Vec<(String, String)>> {
        executable_mix_queries(main_db, id).await
    }

    async fn count_by_first_letter(main_db: &MainDbConnection) -> Result<Vec<(String, i32)>> {
        let results = mixes::Entity::find()
            .select_only()
            .column(mixes::Column::Group)
            .column_as(mixes::Column::Id.count(), "count")
            .group_by(mixes::Column::Group)
            .into_tuple::<(String, i32)>()
            .all(main_db)
            .await
            .with_context(|| "Failed to count collection by first letter")?;

        Ok(results)
    }

    async fn get_groups(
        main_db: &MainDbConnection,
        group_titles: Vec<String>,
    ) -> Result<Vec<(String, Vec<(Self, HashSet<i32>)>)>> {
        get_mixes_groups(main_db, group_titles)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get collection groups: {e}"))
    }

    async fn get_by_ids(main_db: &MainDbConnection, ids: &[i32]) -> Result<Vec<Self>> {
        mixes::Entity::find()
            .filter(mixes::Column::Id.is_in(ids.to_vec()))
            .all(main_db)
            .await
            .with_context(|| "Failed to get collection item by ids")
    }

    async fn list(
        main_db: &MainDbConnection,
        limit: u64,
        mode: CollectionQueryListMode,
    ) -> Result<Vec<Self>> {
        match mode {
            CollectionQueryListMode::Name => {
                mixes::Entity::find()
                    .order_by_asc(mixes::Column::Name)
                    .limit(limit)
                    .all(main_db)
                    .await
            }
            CollectionQueryListMode::Forward => {
                mixes::Entity::find().limit(limit).all(main_db).await
            }
            CollectionQueryListMode::Reverse => {
                mixes::Entity::find()
                    .order_by_desc(mixes::Column::Id)
                    .limit(limit)
                    .all(main_db)
                    .await
            }

            CollectionQueryListMode::Random => {
                mixes::Entity::find()
                    .order_by(Expr::from(Func::random()), Order::Asc)
                    .limit(limit)
                    .all(main_db)
                    .await
            }
        }
        .with_context(|| "Failed to get collection list")
    }

    fn id(&self) -> i32 {
        self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn readonly(&self) -> bool {
        self.locked
    }
}

async fn author_mix(
    tx: &DatabaseTransaction,
    store: &SeaOrmSyncStore,
    mix: &mixes::Model,
) -> Result<()> {
    author_source_on(
        tx,
        store,
        ObjectKey {
            collection: Collection::Mixes,
            id: mix.source_uuid.parse()?,
        },
    )
    .await
}

/// A stored mix mode that is not one of the known numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MixModeError {
    #[error("unknown stored mix playback mode {0}")]
    Unknown(i32),
}

// The stored and synced form of a mix's playback mode stays numeric, because changing it
// changes the sync journal format. These two functions are the only place the numbers exist;
// 99, and a missing value, stand for "keep the player's mode".
const STORED_KEEP_PLAYBACK_MODE: i32 = 99;

/// The number a mix's playback mode is stored and synced as.
pub fn stored_mix_mode(mode: Option<PlaybackMode>) -> i32 {
    match mode {
        Some(PlaybackMode::Sequential) => 0,
        Some(PlaybackMode::RepeatOne) => 1,
        Some(PlaybackMode::RepeatAll) => 2,
        Some(PlaybackMode::Shuffle) => 3,
        None => STORED_KEEP_PLAYBACK_MODE,
    }
}

/// The playback mode of a stored mix row, `None` when the mix keeps the player's mode.
pub fn mix_playback_mode(row: &mixes::Model) -> Result<Option<PlaybackMode>, MixModeError> {
    let Some(stored) = row.mode else {
        return Ok(None);
    };
    match stored {
        0 => Ok(Some(PlaybackMode::Sequential)),
        1 => Ok(Some(PlaybackMode::RepeatOne)),
        2 => Ok(Some(PlaybackMode::RepeatAll)),
        3 => Ok(Some(PlaybackMode::Shuffle)),
        STORED_KEEP_PLAYBACK_MODE => Ok(None),
        other => Err(MixModeError::Unknown(other)),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn create_mix(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    name: String,
    group: String,
    mode: Option<PlaybackMode>,
    locked: bool,
    queries: Vec<(String, String)>,
) -> Result<mixes::Model> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = mixes::ActiveModel {
        name: Set(name),
        group: Set(group),
        // The flag is a synced field of the mix; no mix is a scriptlet, so it is always false.
        scriptlet_mode: Set(false),
        mode: Set(Some(stored_mix_mode(mode))),
        locked: Set(locked),
        source_uuid: Set(Uuid::new_v4().to_string()),
        ..Default::default()
    }
    .insert(&tx)
    .await?;
    add_term(&tx, CollectionQueryType::Mix, row.id, &row.name).await?;
    replace_queries_on(&tx, &row.source_uuid, queries, 0).await?;
    author_mix(&tx, store, &row).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn get_all_mixes(db: &DatabaseConnection) -> Result<Vec<mixes::Model>> {
    Ok(mixes::Entity::find().all(db).await?)
}
pub async fn get_mix_by_id(db: &DatabaseConnection, id: i32) -> Result<mixes::Model> {
    mixes::Entity::find_by_id(id)
        .one(db)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix" })
        .map_err(Into::into)
}

/// What an update does to a mix's playback mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MixModeUpdate {
    /// Leave the stored mode as it is.
    Unchanged,
    /// Make the mix keep the player's mode.
    KeepPlayerMode,
    /// Make the mix play in this mode.
    Set(PlaybackMode),
}

#[allow(clippy::too_many_arguments)]
pub async fn update_mix(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    id: i32,
    name: Option<String>,
    group: Option<String>,
    mode: MixModeUpdate,
    locked: Option<bool>,
    queries: Option<Vec<(String, String)>>,
) -> Result<mixes::Model> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = mixes::Entity::find_by_id(id)
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix" })?;
    let mut model: mixes::ActiveModel = row.into();
    if let Some(v) = name {
        model.name = Set(v);
    }
    if let Some(v) = group {
        model.group = Set(v);
    }
    match mode {
        MixModeUpdate::Unchanged => {}
        MixModeUpdate::KeepPlayerMode => model.mode = Set(Some(stored_mix_mode(None))),
        MixModeUpdate::Set(v) => model.mode = Set(Some(stored_mix_mode(Some(v)))),
    }
    if let Some(v) = locked {
        model.locked = Set(v);
    }
    let row = model.update(&tx).await?;
    if let Some(queries) = queries {
        replace_queries_on(&tx, &row.source_uuid, queries, 0).await?;
    }
    add_term(&tx, CollectionQueryType::Mix, row.id, &row.name).await?;
    author_mix(&tx, store, &row).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn remove_mix(db: &DatabaseConnection, store: &SeaOrmSyncStore, id: i32) -> Result<()> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = mixes::Entity::find_by_id(id)
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix" })?;
    let key = ObjectKey {
        collection: Collection::Mixes,
        id: row.source_uuid.parse()?,
    };
    remove_term(&tx, CollectionQueryType::Mix, id).await?;
    apply(&tx, &key, None).await?;
    store.author_on(&tx, key, None).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn replace_mix_queries(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    mix_id: i32,
    mix_source_uuid: &str,
    queries: Vec<(String, String)>,
    group: Option<i32>,
) -> Result<()> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let mix = mixes::Entity::find_by_id(mix_id)
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix" })?;
    anyhow::ensure!(mix.source_uuid == mix_source_uuid, "mix identity changed");
    replace_queries_on(&tx, &mix.source_uuid, queries, group.unwrap_or_default()).await?;
    author_mix(&tx, store, &mix).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn get_mix_queries_by_mix_id(
    db: &DatabaseConnection,
    mix_id: i32,
) -> Result<Vec<MixQueryView>> {
    let mix = mixes::Entity::find_by_id(mix_id)
        .one(db)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix" })?;
    let mut views = query_views_on(db, &mix.source_uuid).await?;
    for view in &mut views {
        super::browse::editable_clause(db, view).await?;
    }
    Ok(views)
}
pub async fn executable_mix_queries(
    db: &DatabaseConnection,
    mix_id: i32,
) -> Result<Vec<(String, String)>> {
    let mix = mixes::Entity::find_by_id(mix_id)
        .one(db)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix" })?;
    executable_queries_on(db, &mix.source_uuid).await
}
pub async fn remove_mix_query(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    id: i32,
) -> Result<()> {
    use sync_orm::owned_list::{ListBudget, OwnedListPolicy};
    type Clauses = OwnedListPolicy<mix_queries::Entity, MixClauseMap>;
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = mix_queries::Entity::find_by_id(id)
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix clause" })?;
    let mix = mixes::Entity::find()
        .filter(mixes::Column::SourceUuid.eq(&row.mix_uuid))
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix" })?;
    let owner = [row.mix_uuid.into()];
    let mut items = Clauses::read_on(&tx, &owner, Clauses::read_ceiling()).await?;
    items.retain(|item| item.id.to_string() != row.source_uuid);
    for (index, item) in items.iter_mut().enumerate() {
        item.position = index as i32;
    }
    Clauses::prepare_on(
        &tx,
        &owner,
        &items,
        ListBudget {
            max_reads: 129,
            max_mutations: 384,
        },
    )
    .await?
    .apply_on(&tx)
    .await?;
    author_mix(&tx, store, &mix).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub enum QueryOperator {
    LibAll(bool),
    LibArtist(i32),
    LibArtistId(Uuid),
    LibAlbum(i32),
    LibRelease(Uuid),
    LibAlbumArtist(String),
    LibLabel(String),
    LibGenre(i32),
    LibPlaylist(i32),
    LibTrack(i32),
    LibRandom(i32),
    LibQueue(bool),
    LibDirectoryDeep(String),
    LibDirectoryShallow(String),
    /// An artist's number and the section of its page: the songs of the section's releases,
    /// release by release. A local library sorts its catalog's releases into the sections.
    LibArtistSection(i32, ArtistSection),
    /// An artist's number: the artist's songs, most listened first. It stands alone.
    LibArtistTracks(i32),
    SortTrackNumber(bool),
    SortLastModified(bool),
    SortDuration(bool),
    SortPlayedthrough(bool),
    SortSkipped(bool),
    FilterLiked(bool),
    FilterWithCoverArt(bool),
    FilterAnalyzed(bool),
    FilterTone {
        axis: ToneAxis,
        mode: ToneMode,
        value: f64,
    },
    FilterTag {
        kind: Option<TagKind>,
        negated: bool,
        term: String,
    },
    PipeLimit(u64),
    PipeRecommend(i32),
    PipeStation(String),
}

pub async fn add_item_to_mix(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    mix_id: i32,
    operator: String,
    parameter: String,
) -> Result<mix_queries::Model> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let mix = mixes::Entity::find_by_id(mix_id)
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "mix" })?;
    let row = add_query_on(&tx, &mix.source_uuid, operator, parameter).await?;
    author_mix(&tx, store, &mix).await?;
    tx.commit().await?;
    Ok(row)
}

/// Seed any missing built-in semantic stations inside an existing transaction.
///
/// Uses deterministic UUIDv5 `source_uuid` values so independent peers upgrading an existing
/// replicated library converge on the same CRDT `ObjectKey` without creating duplicates.
/// Never touches `\u{200B}Liked` or `\u{200B}Mix 1..9`.
async fn ensure_builtin_semantic_stations_on(
    tx: &DatabaseTransaction,
    store: Option<&SeaOrmSyncStore>,
) -> Result<usize> {
    let mut created = 0usize;
    for spec in &SEMANTIC_TONE_CHANNELS {
        let uuid = builtin_station_source_uuid(spec.slug);
        let name = format!("\u{200B}{}", spec.display_name);

        let existing = mixes::Entity::find()
            .filter(
                Condition::any()
                    .add(mixes::Column::SourceUuid.eq(&uuid))
                    .add(
                        Condition::all()
                            .add(mixes::Column::Name.eq(&name))
                            .add(mixes::Column::Group.eq(BUILTIN_MIX_GROUP)),
                    ),
            )
            .one(tx)
            .await?;

        if let Some(mix) = existing {
            if mix_queries::Entity::find()
                .filter(mix_queries::Column::MixUuid.eq(&mix.source_uuid))
                .count(tx)
                .await?
                == 0
            {
                replace_queries_on(tx, &mix.source_uuid, builtin_station_queries(spec.slug), 0)
                    .await?;
                if let Some(store) = store {
                    author_mix(tx, store, &mix).await?;
                }
            }
            continue;
        }

        let row = mixes::ActiveModel {
            name: Set(name),
            group: Set(BUILTIN_MIX_GROUP.to_owned()),
            scriptlet_mode: Set(false),
            mode: Set(Some(stored_mix_mode(None))),
            locked: Set(true),
            source_uuid: Set(uuid),
            ..Default::default()
        }
        .insert(tx)
        .await?;
        add_term(tx, CollectionQueryType::Mix, row.id, &row.name).await?;
        replace_queries_on(tx, &row.source_uuid, builtin_station_queries(spec.slug), 0).await?;
        if let Some(store) = store {
            author_mix(tx, store, &row).await?;
        }
        created += 1;
    }
    Ok(created)
}

/// Idempotently ensure all 13 built-in semantic stations exist in a replicated library.
///
/// Safe to call on every library open: already-present stations are left untouched, and
/// newly inserted stations are authored through the CRDT sync store with deterministic UUIDs.
pub async fn ensure_builtin_semantic_stations(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
) -> Result<usize> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let created = ensure_builtin_semantic_stations_on(&tx, Some(store)).await?;
    tx.commit().await?;
    Ok(created)
}

/// Initialize built-in clauses only before a replication namespace exists.
pub async fn initialize_mix_queries_before_replication(db: &DatabaseConnection) -> Result<()> {
    let tx = db.begin().await?;
    anyhow::ensure!(
        causal_store::list_namespace_ids_on(&tx, 1)
            .await?
            .is_empty(),
        "replica already initialized"
    );
    let all = mixes::Entity::find()
        .filter(
            Condition::all()
                .add(mixes::Column::Name.starts_with("\u{200B}"))
                .add(mixes::Column::Group.eq(BUILTIN_MIX_GROUP))
                .add(mixes::Column::Locked.eq(true))
                .add(mixes::Column::ScriptletMode.eq(false)),
        )
        .all(&tx)
        .await?;
    for mix in all {
        if mix_queries::Entity::find()
            .filter(mix_queries::Column::MixUuid.eq(&mix.source_uuid))
            .count(&tx)
            .await?
            == 0
        {
            let mut queries = vec![("lib::all".to_owned(), "true".to_owned())];
            if mix.name == "\u{200B}Liked" {
                queries.push(("filter::liked".into(), "true".into()));
            } else if mix.name.starts_with("\u{200B}Mix ")
                && let Some(n) = mix.name.split_whitespace().last()
            {
                queries.push(("pipe::limit".into(), "50".into()));
                queries.push(("pipe::recommend".into(), n.into()));
            } else if let Some(slug) = builtin_station_slug_from_mix_name(&mix.name) {
                queries.push(("pipe::limit".into(), "50".into()));
                queries.push(("pipe::station".into(), slug.to_owned()));
            }
            replace_queries_on(&tx, &mix.source_uuid, queries, 0).await?;
        }
    }
    ensure_builtin_semantic_stations_on(&tx, None).await?;
    tx.commit().await?;
    Ok(())
}

/// The text of a clause is not a valid use of the mix query language.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueryParseError {
    #[error(transparent)]
    UnknownOperator(#[from] UnknownOperator),
    #[error("invalid parameter `{parameter}` for mix query operator `{}`", operator.syntax())]
    InvalidParameter {
        operator: MixOperator,
        parameter: String,
    },
}

impl From<QueryParseError> for ExpectedError {
    fn from(error: QueryParseError) -> Self {
        ExpectedError::InvalidInput {
            detail: error.to_string(),
        }
    }
}

impl QueryOperator {
    /// Reads one clause of the syntax: an operator and its parameter text.
    pub fn parse(operator: &str, parameter: &str) -> Result<Self, QueryParseError> {
        let operator = MixOperator::from_syntax(operator)?;
        let invalid = || QueryParseError::InvalidParameter {
            operator,
            parameter: parameter.to_owned(),
        };
        let flag = || parameter.parse::<bool>().map_err(|_| invalid());
        let number = || parameter.parse::<i32>().map_err(|_| invalid());
        let text = || {
            let value = parameter.trim();
            if value.is_empty() {
                Err(invalid())
            } else {
                Ok(value.to_owned())
            }
        };
        Ok(match operator {
            MixOperator::LibAll => Self::LibAll(flag()?),
            MixOperator::LibArtist => Self::LibArtist(number()?),
            MixOperator::LibArtistId => {
                Self::LibArtistId(parameter.parse().map_err(|_| invalid())?)
            }
            MixOperator::LibAlbum => Self::LibAlbum(number()?),
            MixOperator::LibRelease => Self::LibRelease(parameter.parse().map_err(|_| invalid())?),
            MixOperator::LibAlbumArtist => Self::LibAlbumArtist(text()?),
            MixOperator::LibLabel => Self::LibLabel(text()?),
            MixOperator::LibGenre => Self::LibGenre(number()?),
            MixOperator::LibPlaylist => Self::LibPlaylist(number()?),
            MixOperator::LibTrack => Self::LibTrack(number()?),
            MixOperator::LibRandom => Self::LibRandom(number()?),
            MixOperator::LibQueue => Self::LibQueue(flag()?),
            MixOperator::LibDirectoryDeep => Self::LibDirectoryDeep(parameter.to_owned()),
            MixOperator::LibDirectoryShallow => Self::LibDirectoryShallow(parameter.to_owned()),
            MixOperator::LibArtistSection => {
                let (artist, section) = parameter.split_once(':').ok_or_else(invalid)?;
                Self::LibArtistSection(
                    artist.parse().map_err(|_| invalid())?,
                    ArtistSection::from_syntax(section).ok_or_else(invalid)?,
                )
            }
            MixOperator::LibArtistTracks => Self::LibArtistTracks(number()?),
            MixOperator::SortTrackNumber => Self::SortTrackNumber(flag()?),
            MixOperator::SortLastModified => Self::SortLastModified(flag()?),
            MixOperator::SortDuration => Self::SortDuration(flag()?),
            MixOperator::SortPlayedthrough => Self::SortPlayedthrough(flag()?),
            MixOperator::SortSkipped => Self::SortSkipped(flag()?),
            MixOperator::FilterLiked => Self::FilterLiked(flag()?),
            MixOperator::FilterWithCoverArt => Self::FilterWithCoverArt(flag()?),
            MixOperator::FilterAnalyzed => Self::FilterAnalyzed(flag()?),
            MixOperator::FilterTone { axis, mode } => {
                let value = parameter.parse::<f64>().map_err(|_| invalid())?;
                if !value.is_finite() || (mode == ToneMode::Sigma && value <= 0.0) {
                    return Err(invalid());
                }
                Self::FilterTone { axis, mode, value }
            }
            MixOperator::FilterTag { kind, negated } => Self::FilterTag {
                kind,
                negated,
                term: text()?,
            },
            MixOperator::PipeLimit => {
                Self::PipeLimit(parameter.parse::<u64>().map_err(|_| invalid())?)
            }
            MixOperator::PipeRecommend => Self::PipeRecommend(number()?),
            MixOperator::PipeStation => {
                let slug = parameter.trim();
                if !is_valid_station_slug(slug) {
                    return Err(invalid());
                }
                Self::PipeStation(slug.to_owned())
            }
        })
    }

    pub fn operator(&self) -> MixOperator {
        match self {
            Self::LibAll(_) => MixOperator::LibAll,
            Self::LibArtist(_) => MixOperator::LibArtist,
            Self::LibArtistId(_) => MixOperator::LibArtistId,
            Self::LibAlbum(_) => MixOperator::LibAlbum,
            Self::LibRelease(_) => MixOperator::LibRelease,
            Self::LibAlbumArtist(_) => MixOperator::LibAlbumArtist,
            Self::LibLabel(_) => MixOperator::LibLabel,
            Self::LibGenre(_) => MixOperator::LibGenre,
            Self::LibPlaylist(_) => MixOperator::LibPlaylist,
            Self::LibTrack(_) => MixOperator::LibTrack,
            Self::LibRandom(_) => MixOperator::LibRandom,
            Self::LibQueue(_) => MixOperator::LibQueue,
            Self::LibDirectoryDeep(_) => MixOperator::LibDirectoryDeep,
            Self::LibDirectoryShallow(_) => MixOperator::LibDirectoryShallow,
            Self::LibArtistSection(..) => MixOperator::LibArtistSection,
            Self::LibArtistTracks(_) => MixOperator::LibArtistTracks,
            Self::SortTrackNumber(_) => MixOperator::SortTrackNumber,
            Self::SortLastModified(_) => MixOperator::SortLastModified,
            Self::SortDuration(_) => MixOperator::SortDuration,
            Self::SortPlayedthrough(_) => MixOperator::SortPlayedthrough,
            Self::SortSkipped(_) => MixOperator::SortSkipped,
            Self::FilterLiked(_) => MixOperator::FilterLiked,
            Self::FilterWithCoverArt(_) => MixOperator::FilterWithCoverArt,
            Self::FilterAnalyzed(_) => MixOperator::FilterAnalyzed,
            Self::FilterTone { axis, mode, .. } => MixOperator::FilterTone {
                axis: *axis,
                mode: *mode,
            },
            Self::FilterTag { kind, negated, .. } => MixOperator::FilterTag {
                kind: *kind,
                negated: *negated,
            },
            Self::PipeLimit(_) => MixOperator::PipeLimit,
            Self::PipeRecommend(_) => MixOperator::PipeRecommend,
            Self::PipeStation(_) => MixOperator::PipeStation,
        }
    }

    /// The clause as the syntax writes it.
    pub fn syntax(&self) -> (&'static str, String) {
        let parameter = match self {
            Self::LibAll(value)
            | Self::LibQueue(value)
            | Self::SortTrackNumber(value)
            | Self::SortLastModified(value)
            | Self::SortDuration(value)
            | Self::SortPlayedthrough(value)
            | Self::SortSkipped(value)
            | Self::FilterLiked(value)
            | Self::FilterWithCoverArt(value)
            | Self::FilterAnalyzed(value) => value.to_string(),
            Self::LibArtist(id)
            | Self::LibAlbum(id)
            | Self::LibGenre(id)
            | Self::LibPlaylist(id)
            | Self::LibTrack(id)
            | Self::LibRandom(id)
            | Self::LibArtistTracks(id)
            | Self::PipeRecommend(id) => id.to_string(),
            Self::LibDirectoryDeep(path) | Self::LibDirectoryShallow(path) => path.clone(),
            Self::LibRelease(id) | Self::LibArtistId(id) => id.to_string(),
            Self::LibAlbumArtist(value)
            | Self::LibLabel(value)
            | Self::FilterTag { term: value, .. }
            | Self::PipeStation(value) => value.clone(),
            Self::FilterTone { value, .. } => value.to_string(),
            Self::LibArtistSection(artist, section) => format!("{artist}:{}", section.syntax()),
            Self::PipeLimit(limit) => limit.to_string(),
        };
        (self.operator().syntax(), parameter)
    }
}

#[derive(Debug, Clone, Default)]
struct ToneAxisConstraint {
    min: Option<f64>,
    max: Option<f64>,
    target: Option<f64>,
    sigma: Option<f64>,
}

#[derive(Debug, Clone)]
struct TagClause {
    kind: Option<TagKind>,
    negated: bool,
    term: String,
    min_prob: Option<f64>,
}

#[derive(Debug, Clone)]
struct StationClause {
    slug: String,
    min_prob: Option<f64>,
}

/// Evaluates flat semantic mix clauses directly against `media_analysis_semantic_tone` records.
#[derive(Debug, Clone, Default)]
pub(crate) struct SemanticMixPlan {
    stations: Vec<StationClause>,
    tags: Vec<TagClause>,
    tones: HashMap<ToneAxis, ToneAxisConstraint>,
}

impl SemanticMixPlan {
    pub(crate) fn is_empty(&self) -> bool {
        self.stations.is_empty() && self.tags.is_empty() && self.tones.is_empty()
    }

    /// Returns whether any clause in this plan reads the dense embedding vector.
    /// Flat station, tag, and tone clauses only read channels/tags/tones/BPM/key.
    pub(crate) fn needs_embedding(&self) -> bool {
        false
    }

    pub(crate) fn push_station(&mut self, slug: String, min_prob: Option<f64>) {
        self.stations.push(StationClause { slug, min_prob });
    }

    pub(crate) fn push_tag(
        &mut self,
        kind: Option<TagKind>,
        negated: bool,
        term: String,
        min_prob: Option<f64>,
    ) {
        self.tags.push(TagClause {
            kind,
            negated,
            term,
            min_prob,
        });
    }

    pub(crate) fn push_tone(&mut self, axis: ToneAxis, mode: ToneMode, value: f64) {
        let entry = self.tones.entry(axis).or_default();
        match mode {
            ToneMode::Min => {
                entry.min = Some(entry.min.map_or(value, |prev| prev.max(value)));
            }
            ToneMode::Max => {
                entry.max = Some(entry.max.map_or(value, |prev| prev.min(value)));
            }
            ToneMode::Target => {
                entry.target = Some(value);
            }
            ToneMode::Sigma => {
                entry.sigma = Some(value);
            }
        }
    }

    pub(crate) fn validate(&self) -> Result<(), ExpectedError> {
        for (&axis, constraint) in &self.tones {
            if let (Some(min), Some(max)) = (constraint.min, constraint.max)
                && min > max
            {
                return Err(ExpectedError::InvalidInput {
                    detail: format!(
                        "tone axis `{}` min ({min}) exceeds max ({max})",
                        axis.syntax()
                    ),
                });
            }
            if constraint.sigma.is_some() && constraint.target.is_none() {
                return Err(ExpectedError::InvalidInput {
                    detail: format!(
                        "filter::tone.{}.sigma requires filter::tone.{}.target",
                        axis.syntax(),
                        axis.syntax()
                    ),
                });
            }
        }
        Ok(())
    }

    fn evaluate(&self, rec: &super::semantic_tone::LoadedSemanticToneRecord) -> Option<f64> {
        let mut combined = 1.0f64;

        for station in &self.stations {
            let score = rec
                .channels
                .get(&station.slug)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            if let Some(threshold) = station.min_prob
                && score < threshold
            {
                return None;
            }
            combined *= score;
        }

        for tag in &self.tags {
            let raw = record_tag_score(rec, &tag.term, tag.kind);
            let score = if tag.negated {
                (1.0 - raw).clamp(0.0, 1.0)
            } else {
                raw
            };
            if let Some(threshold) = tag.min_prob
                && score < threshold
            {
                return None;
            }
            combined *= score;
        }

        for (&axis, constraint) in &self.tones {
            let value = record_tone_value(rec, axis);
            if let Some(min) = constraint.min
                && value < min
            {
                return None;
            }
            if let Some(max) = constraint.max
                && value > max
            {
                return None;
            }
            if let Some(target) = constraint.target {
                let sigma = constraint.sigma.unwrap_or_else(|| axis.default_sigma());
                let gaussian = (-0.5 * ((value - target) / sigma).powi(2)).exp();
                combined *= gaussian.clamp(0.0, 1.0);
            }
        }

        if combined > 0.0 { Some(combined) } else { None }
    }
}

fn record_tone_value(rec: &super::semantic_tone::LoadedSemanticToneRecord, axis: ToneAxis) -> f64 {
    match axis {
        ToneAxis::Bpm => rec.bpm,
        ToneAxis::BpmConfidence => rec.bpm_confidence,
        ToneAxis::FeelHz => rec.feel_hz,
        ToneAxis::Valence
        | ToneAxis::Arousal
        | ToneAxis::Energy
        | ToneAxis::Danceability
        | ToneAxis::Acousticness
        | ToneAxis::Instrumentalness => rec.tones.get(axis.syntax()).copied().unwrap_or(0.0),
    }
}

fn default_station_threshold(slug: &str) -> Option<f64> {
    SEMANTIC_TONE_CHANNELS
        .iter()
        .find(|spec| spec.slug == slug)
        .map(|spec| spec.threshold)
}

fn record_tag_score_direct(
    rec: &super::semantic_tone::LoadedSemanticToneRecord,
    term: &str,
    kind: Option<TagKind>,
) -> f64 {
    let lower = term.to_lowercase();
    if let Some(k) = kind {
        let qualified = format!("{}:{lower}", k.syntax());
        return rec
            .tags
            .get(&qualified)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
    }
    let mut best = rec.tags.get(&lower).copied().unwrap_or(0.0);
    for k in TagKind::ALL {
        let qualified = format!("{}:{lower}", k.syntax());
        if let Some(&v) = rec.tags.get(&qualified) {
            best = best.max(v);
        }
    }
    best.clamp(0.0, 1.0)
}

fn record_tag_score(
    rec: &super::semantic_tone::LoadedSemanticToneRecord,
    term: &str,
    kind: Option<TagKind>,
) -> f64 {
    let mut best = record_tag_score_direct(rec, term, kind);
    if let Some((alias_kind, alias_term)) =
        semantic_tone::resolve_legacy_tag_alias(term, kind.map(TagKind::syntax))
    {
        let mapped_kind = alias_kind.and_then(|k| match k {
            "mood" => Some(TagKind::Mood),
            "genre" => Some(TagKind::Genre),
            "instrument" => Some(TagKind::Instrument),
            _ => None,
        });
        best = best.max(record_tag_score_direct(rec, alias_term, mapped_kind));
    }
    best.clamp(0.0, 1.0)
}

fn split_optional_min_prob(parameter: &str) -> Result<(&str, Option<f64>), ExpectedError> {
    if let Some((head, tail)) = parameter.rsplit_once(',')
        && let Ok(min_prob) = tail.trim().parse::<f64>()
    {
        if !min_prob.is_finite() || !(0.0..=1.0).contains(&min_prob) {
            return Err(ExpectedError::InvalidInput {
                detail: format!("invalid probability threshold `{tail}`"),
            });
        }
        return Ok((head.trim(), Some(min_prob)));
    }
    Ok((parameter.trim(), None))
}

/// Read-only compatibility fallback for PR #1062 legacy semantic clauses
/// (`pipe::semantic_tone`, `filter::tone` with `axis:lo..hi` or `axis~center:sigma`,
/// and `filter::tag` with `kind:term` or `,min_prob`).
fn try_parse_legacy_semantic_clause(
    operator: &str,
    parameter: &str,
    plan: &mut SemanticMixPlan,
) -> Result<bool, ExpectedError> {
    match operator {
        "pipe::semantic_tone" => {
            let (raw_slug, min_prob) = split_optional_min_prob(parameter)?;
            let slug = raw_slug.to_lowercase();
            if !is_valid_station_slug(&slug) {
                return Err(ExpectedError::InvalidInput {
                    detail: format!("invalid legacy pipe::semantic_tone channel `{raw_slug}`"),
                });
            }
            let min_prob = min_prob.or_else(|| default_station_threshold(&slug));
            plan.push_station(slug, min_prob);
            Ok(true)
        }
        "filter::tone" => {
            let trimmed = parameter.trim();
            if let Some((axis_s, bounds)) = trimmed.split_once(':')
                && let Some((lo_s, hi_s)) = bounds.split_once("..")
            {
                let axis = ToneAxis::from_syntax(axis_s.trim()).ok_or_else(|| {
                    ExpectedError::InvalidInput {
                        detail: format!("invalid legacy filter::tone axis `{axis_s}`"),
                    }
                })?;
                let lo: f64 = lo_s
                    .trim()
                    .parse()
                    .ok()
                    .filter(|v: &f64| v.is_finite())
                    .ok_or_else(|| ExpectedError::InvalidInput {
                        detail: format!("invalid legacy filter::tone lower bound `{lo_s}`"),
                    })?;
                let hi: f64 = hi_s
                    .trim()
                    .parse()
                    .ok()
                    .filter(|v: &f64| v.is_finite())
                    .ok_or_else(|| ExpectedError::InvalidInput {
                        detail: format!("invalid legacy filter::tone upper bound `{hi_s}`"),
                    })?;
                plan.push_tone(axis, ToneMode::Min, lo);
                plan.push_tone(axis, ToneMode::Max, hi);
                return Ok(true);
            }
            if let Some((axis_s, rest)) = trimmed.split_once('~')
                && let Some((center_s, sigma_s)) = rest.split_once(':')
            {
                let axis = ToneAxis::from_syntax(axis_s.trim()).ok_or_else(|| {
                    ExpectedError::InvalidInput {
                        detail: format!("invalid legacy filter::tone axis `{axis_s}`"),
                    }
                })?;
                let center: f64 = center_s
                    .trim()
                    .parse()
                    .ok()
                    .filter(|v: &f64| v.is_finite())
                    .ok_or_else(|| ExpectedError::InvalidInput {
                        detail: format!("invalid legacy filter::tone center `{center_s}`"),
                    })?;
                let sigma: f64 = sigma_s
                    .trim()
                    .parse()
                    .ok()
                    .filter(|v: &f64| v.is_finite() && *v > 0.0)
                    .ok_or_else(|| ExpectedError::InvalidInput {
                        detail: format!("invalid legacy filter::tone sigma `{sigma_s}`"),
                    })?;
                plan.push_tone(axis, ToneMode::Target, center);
                plan.push_tone(axis, ToneMode::Sigma, sigma);
                return Ok(true);
            }
            Err(ExpectedError::InvalidInput {
                detail: format!("invalid legacy filter::tone parameter `{parameter}`"),
            })
        }
        "filter::tag" => {
            let (head, min_prob) = split_optional_min_prob(parameter)?;
            let legacy_qualified = head.split_once(':').and_then(|(kind_s, term)| {
                let kind = match kind_s.trim().to_lowercase().as_str() {
                    "mood" => Some(TagKind::Mood),
                    "genre" => Some(TagKind::Genre),
                    "instrument" => Some(TagKind::Instrument),
                    _ => None,
                }?;
                let term = term.trim();
                if term.is_empty() {
                    None
                } else {
                    Some((kind, term))
                }
            });
            if let Some((kind, term)) = legacy_qualified {
                plan.push_tag(Some(kind), false, term.to_owned(), min_prob);
                return Ok(true);
            }
            if min_prob.is_some() {
                if head.is_empty() {
                    return Err(ExpectedError::InvalidInput {
                        detail: format!("invalid legacy filter::tag parameter `{parameter}`"),
                    });
                }
                plan.push_tag(None, false, head.to_owned(), min_prob);
                return Ok(true);
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn catalog_track_number() -> Expr {
    use catalog_audio::Column as Audio;
    let disc: Expr = Func::coalesce([column(Audio::DiscNumber), Expr::val(0)]).into();
    let position = disc.mul(1000).add(column(Audio::TrackNumber));
    let query = Query::select()
        .expr(position)
        .from(catalog_audio::Entity)
        .and_where(column(Audio::FileId).eq(column(media_files::Column::Id)))
        .to_owned();
    Expr::SubQuery(None, Box::new(query.into()))
}

fn album_alias_condition(ids: Vec<i32>) -> Expr {
    // Resolve older public album IDs to catalog tracks using their portable identities.
    use crate::entities::portable_albums as editions;
    use catalog_audio::Column as Audio;
    use editions::Column as Edition;
    use track_album_sources::Column as Link;
    let uuids = Query::select()
        .column(Edition::SourceUuid)
        .from(editions::Entity)
        .and_where(Edition::Id.is_in(ids))
        .to_owned();
    let linked = Query::select()
        .column(Link::TrackUuid)
        .from(track_album_sources::Entity)
        .and_where(column(Link::AlbumUuid).in_subquery(uuids.clone()))
        .to_owned();

    // Read membership from the audio's resolved edition, including a migrated edition UUID.
    // A UNION keeps each branch on its own index; an OR of the two would scan the audio.
    let mut by_edition = Query::select()
        .column(Audio::FileId.as_column_ref())
        .from(catalog_audio::Entity)
        .inner_join(
            discs::Entity,
            column(Audio::DiscId).eq(column(discs::Column::Id)),
        )
        .and_where(column(discs::Column::AlbumId).in_subquery(uuids))
        .to_owned();
    let by_source = Query::select()
        .column(Audio::FileId.as_column_ref())
        .from(catalog_audio::Entity)
        .and_where(column(Audio::Id).in_subquery(linked))
        .to_owned();
    let tracks = by_edition.union(UnionType::Distinct, by_source).to_owned();
    column(media_files::Column::Id).in_subquery(tracks)
}

enum AlbumProperty {
    Artist,
    Label,
}

fn album_property_condition(property: AlbumProperty, name: &str) -> SimpleExpr {
    use catalog_audio::Column as A;
    use credits::Column as C;
    use discs::Column as D;

    // Each branch uses its own covering index to locate contributing tracks.
    let albums = match property {
        AlbumProperty::Artist => Query::select()
            .column(D::AlbumId.as_column_ref())
            .from(credits::Entity)
            .inner_join(
                catalog_audio::Entity,
                column(A::FileId).eq(column(C::FileId)),
            )
            .inner_join(discs::Entity, column(D::Id).eq(column(A::DiscId)))
            .and_where(C::Scope.eq(0))
            .and_where(C::Role.eq("Primary Artist"))
            .and_where(nocase(column(C::CreditedAs)).eq(name))
            .to_owned(),
        AlbumProperty::Label => labeled_albums(name),
    };
    let files = Query::select()
        .column(A::FileId.as_column_ref())
        .from(discs::Entity)
        .inner_join(catalog_audio::Entity, column(A::DiscId).eq(column(D::Id)))
        .and_where(column(D::AlbumId).in_subquery(albums))
        .to_owned();
    column(media_files::Column::Id).in_subquery(files)
}

fn labeled_albums(name: &str) -> SelectStatement {
    use catalog_audio::Column as A;
    use catalog_values::Column as V;
    use discs::Column as D;
    Query::select()
        .column(D::AlbumId.as_column_ref())
        .from(catalog_values::Entity)
        .inner_join(
            catalog_audio::Entity,
            column(A::FileId).eq(column(V::FileId)),
        )
        .inner_join(discs::Entity, column(D::Id).eq(column(A::DiscId)))
        .and_where(V::Scope.eq(0))
        .and_where(V::Field.eq("labels"))
        .and_where(V::Qualifier.eq(""))
        .and_where(nocase(column(V::Value)).eq(name))
        .to_owned()
}

fn artist_condition(ids: Vec<i32>) -> SimpleExpr {
    use crate::entities::portable_artists as artists;
    let targets = Query::select()
        .column(artists::Column::SourceUuid)
        .from(artists::Entity)
        .and_where(artists::Column::Id.is_in(ids))
        .to_owned();
    artist_tracks_condition(targets)
}

pub(super) fn artist_uuid_condition(id: Uuid) -> SimpleExpr {
    let targets = Query::select().expr(Expr::val(id.to_string())).to_owned();
    artist_tracks_condition(targets)
}

fn artist_tracks_condition(targets: SelectStatement) -> SimpleExpr {
    use audio_artists::Column as L;
    use catalog_audio::Column as A;
    use credits::Column as C;
    use recording_credits::Column as G;

    // Catalog artist links, file credits and recording credits share the same UUID.
    // The IS NOT NULL terms let SQLite use the partial artist indexes; an IN test is
    // never true for NULL, so they keep the meaning.
    let matches = |artist: Expr| artist.in_subquery(targets.clone());
    let recorded = Query::select()
        .column(A::Id.as_column_ref())
        .from(recording_credits::Entity)
        .inner_join(
            catalog_audio::Entity,
            column(A::RecordingId).eq(column(G::RecordingId)),
        )
        .and_where(column(G::ArtistId).is_not_null())
        .and_where(matches(column(G::ArtistId)))
        .to_owned();
    let credited = Query::select()
        .column(A::Id.as_column_ref())
        .from(credits::Entity)
        .inner_join(
            catalog_audio::Entity,
            column(A::FileId).eq(column(C::FileId)),
        )
        .and_where(C::Scope.eq(2))
        .and_where(column(C::ArtistId).is_not_null())
        .and_where(matches(column(C::ArtistId)))
        .to_owned();
    let tracks = Query::select()
        .column(L::TrackUuid)
        .from(audio_artists::Entity)
        .and_where(matches(column(L::ArtistUuid)))
        .union(UnionType::Distinct, credited)
        .union(UnionType::Distinct, recorded)
        .to_owned();
    column(media_files::Column::SourceUuid).in_subquery(tracks)
}

// Macro to handle sorting
macro_rules! apply_sorting_macro {
    ($query:expr, $column:expr, $sort_option:expr) => {
        if let Some(asc) = $sort_option {
            $query = $query.order_by($column, if asc { Order::Asc } else { Order::Desc });
        }
    };
}

// Macro to handle subquery filters
macro_rules! add_subquery_filter {
    ($or_condition:expr, $ids:expr, $parent:ident, $entity:ty, $column:expr, $file_column:expr) => {
        if !$ids.is_empty() {
            let parents = $parent::Entity::find()
                .select_only()
                .column($parent::Column::SourceUuid)
                .filter($parent::Column::Id.is_in($ids))
                .into_query();
            let subquery = <$entity>::find()
                .select_only()
                .filter($column.in_subquery(parents))
                .column($file_column)
                .into_query();

            $or_condition = $or_condition.add(
                Expr::col((media_files::Entity, media_files::Column::SourceUuid))
                    .in_subquery(subquery),
            );
        }
    };
}

fn statistics_sum(column: media_file_stats::Column) -> SimpleExpr {
    let sum = Query::select()
        .expr(Func::sum(Expr::col((media_file_stats::Entity, column))))
        .from(media_file_stats::Entity)
        .and_where(
            Expr::col((
                media_file_stats::Entity,
                media_file_stats::Column::TrackUuid,
            ))
            .equals((media_files::Entity, media_files::Column::SourceUuid)),
        )
        .to_owned();
    Func::coalesce([Expr::from(sum), Expr::val(0)]).into()
}

/// Keep a file unless it has a verified current duplicate mark: one whose
/// fingerprint matches the algorithm, configuration, format, and file content
/// checked below. NOT EXISTS avoids repeating a file for each matching
/// fingerprint row.
pub(super) fn not_verified_duplicate() -> SimpleExpr {
    let duplicates = Query::select()
        .expr(Expr::val(1))
        .from(media_file_fingerprint::Entity)
        .and_where(
            Expr::col((
                media_file_fingerprint::Entity,
                media_file_fingerprint::Column::TrackUuid,
            ))
            .equals((media_files::Entity, media_files::Column::SourceUuid)),
        )
        .and_where(
            Expr::col((
                media_file_fingerprint::Entity,
                media_file_fingerprint::Column::IsDuplicated,
            ))
            .eq(1),
        )
        .and_where(
            Expr::col((
                media_file_fingerprint::Entity,
                media_file_fingerprint::Column::Algorithm,
            ))
            .eq("chromaprint"),
        )
        .and_where(
            Expr::col((
                media_file_fingerprint::Entity,
                media_file_fingerprint::Column::Configuration,
            ))
            .eq("rusty-chromaprint-0.3.0/default"),
        )
        .and_where(
            Expr::col((
                media_file_fingerprint::Entity,
                media_file_fingerprint::Column::FormatVersion,
            ))
            .eq(1),
        )
        .and_where(
            Expr::col((
                media_file_fingerprint::Entity,
                media_file_fingerprint::Column::SourceHash,
            ))
            .equals((media_files::Entity, media_files::Column::ContentHash)),
        )
        .and_where(
            Expr::col((
                media_file_fingerprint::Entity,
                media_file_fingerprint::Column::SourceSize,
            ))
            .equals((media_files::Entity, media_files::Column::ContentSize)),
        )
        .to_owned();
    Expr::not_exists(duplicates)
}

pub(super) fn mix_asset_eligibility(
    filter_liked: Option<bool>,
    filter_cover_art: Option<bool>,
    filter_analyzed: Option<bool>,
) -> Condition {
    let mut filter = Condition::all().add(not_verified_duplicate());
    if let Some(liked) = filter_liked {
        // The literal 1 (not a bound value) lets SQLite use the partial index
        // idx_media_file_likes_liked, whose WHERE clause must be implied at plan time.
        let liked_flag = Expr::col((media_file_likes::Entity, media_file_likes::Column::Liked))
            .eq(Expr::cust("1"));
        filter = filter.add(if liked {
            // An IN list can drive the query from the liked tracks alone, instead of
            // testing every file of the library.
            let liked_tracks = Query::select()
                .column(media_file_likes::Column::TrackUuid)
                .from(media_file_likes::Entity)
                .and_where(liked_flag)
                .to_owned();
            Expr::col((media_files::Entity, media_files::Column::SourceUuid))
                .in_subquery(liked_tracks)
        } else {
            let likes = Query::select()
                .expr(Expr::val(1))
                .from(media_file_likes::Entity)
                .and_where(
                    Expr::col((
                        media_file_likes::Entity,
                        media_file_likes::Column::TrackUuid,
                    ))
                    .equals((media_files::Entity, media_files::Column::SourceUuid)),
                )
                .and_where(liked_flag)
                .to_owned();
            Expr::not_exists(likes)
        });
    }

    if let Some(analyzed) = filter_analyzed {
        let current = media_analysis::Entity::find()
            .join(
                JoinType::InnerJoin,
                media_analysis::Relation::MediaFiles.def(),
            )
            .select_only()
            .column(media_analysis::Column::FileId)
            .filter(current_analysis_condition())
            .into_query();
        filter = filter.add(if analyzed {
            media_files::Column::Id.in_subquery(current)
        } else {
            media_files::Column::Id.not_in_subquery(current)
        });
    }

    if let Some(cover_art) = filter_cover_art {
        filter = filter.add(if cover_art {
            media_files::Column::CoverArtUuid.is_not_null()
        } else {
            media_files::Column::CoverArtUuid.is_null()
        });
    }
    filter
}

fn release_condition(id: Uuid, eligibility: Condition) -> SimpleExpr {
    let albums = super::browse::edition_ids(&id.to_string());
    column(media_files::Column::Id).in_subquery(release_assets(albums, eligibility))
}

/// Selects the file that plays each logical track of the releases `albums` selects: the best
/// version of it that `eligibility` keeps, or none when it keeps no version.
pub(super) fn release_assets(albums: SelectStatement, eligibility: Condition) -> SelectStatement {
    use media_files::Column as F;
    use release_tracks::Column as T;
    use track_assets::Column as V;
    use verified::Column as A;
    let codec: Expr = Func::lower(column(A::Codec)).into();
    let lossless = Func::coalesce([
        codec.is_in(["flac", "alac", "wav", "pcm", "aiff", "dsd", "wavpack"]),
        Expr::val(0),
    ]);

    // Apply eligibility before ranking variants and keep the same filter on the Mix output.
    let candidate = Query::select()
        .column(F::Id.as_column_ref())
        .from(media_files::Entity)
        .inner_join(
            track_assets::Entity,
            column(V::FileId)
                .eq(column(F::Id))
                .and(column(V::TrackId).eq(column(T::Id))),
        )
        .inner_join(verified_audio(), column(A::FileId).eq(column(F::Id)))
        .cond_where(eligibility)
        .order_by(F::LocalAvailable.as_column_ref(), Order::Desc)
        .order_by_expr(lossless.into(), Order::Desc)
        .order_by_columns(
            [A::BitsPerSample, A::SampleRate, A::Bitrate].map(|c| (c.as_column_ref(), Order::Desc)),
        )
        .order_by(F::Id.as_column_ref(), Order::Asc)
        .limit(1)
        .to_owned();
    Query::select()
        .expr(Expr::from(candidate))
        .from(release_tracks::Entity)
        .inner_join(
            discs::Entity,
            column(discs::Column::Id).eq(column(T::DiscId)),
        )
        .and_where(column(discs::Column::AlbumId).in_subquery(albums))
        .to_owned()
}

fn sort_media_files(
    mut media_files: Vec<media_files::Model>,
    track_ids: &[i32],
) -> Vec<media_files::Model> {
    let track_id_map: HashMap<i32, usize> = track_ids
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i))
        .collect();

    media_files.sort_by(|a, b| {
        let a_index = track_id_map.get(&a.id);
        let b_index = track_id_map.get(&b.id);

        match (a_index, b_index) {
            (Some(a_idx), Some(b_idx)) => a_idx.cmp(b_idx),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    });

    media_files
}

/// The escape character of the LIKE patterns built by [`escape_like`].
const LIKE_ESCAPE: char = '\\';

/// Escapes `text` so it matches only itself inside a LIKE pattern that uses [`LIKE_ESCAPE`].
fn escape_like(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, LIKE_ESCAPE | '%' | '_') {
            escaped.push(LIKE_ESCAPE);
        }
        escaped.push(c);
    }
    escaped
}

/// An artist page query, which a library answers by itself.
enum ArtistPageQuery {
    Section(i32, ArtistSection),
    Tracks(i32),
}

pub async fn query_mix_media_files(
    main_db: &DatabaseConnection,
    recommend_db: &RecommendationDbConnection,
    queries: Vec<(String, String)>,
    cursor: usize,
    page_size: usize,
    session_queue: &[i32],
) -> Result<Vec<media_files::Model>> {
    query_mix_media_files_with_seed(
        main_db,
        recommend_db,
        queries,
        cursor,
        page_size,
        session_queue,
        None,
    )
    .await
}

/// Query a page of a mix, using the same random ordering for a supplied seed.
/// Reuse the seed across pages to avoid drawing a different random subset.
pub async fn query_mix_media_files_with_seed(
    main_db: &DatabaseConnection,
    recommend_db: &RecommendationDbConnection,
    queries: Vec<(String, String)>,
    cursor: usize,
    page_size: usize,
    session_queue: &[i32],
    random_seed: Option<u64>,
) -> Result<Vec<media_files::Model>> {
    query_mix_media_files_with_roaming(
        main_db,
        recommend_db,
        queries,
        cursor,
        page_size,
        session_queue,
        random_seed,
        RoamingOptions::default(),
    )
    .await
}

/// Query a page of a mix with explicit anchored roaming options.
#[allow(clippy::too_many_arguments)]
pub async fn query_mix_media_files_with_roaming(
    main_db: &DatabaseConnection,
    recommend_db: &RecommendationDbConnection,
    queries: Vec<(String, String)>,
    cursor: usize,
    page_size: usize,
    session_queue: &[i32],
    random_seed: Option<u64>,
    roaming_options: RoamingOptions,
) -> Result<Vec<media_files::Model>> {
    // Edition clauses need current release identities and logical track assets.
    if queries.iter().any(|(operator, parameter)| {
        operator == MixOperator::LibRelease.syntax()
            || (operator == MixOperator::LibAlbum.syntax()
                && parameter.parse::<i32>().is_ok_and(|id| id < 0))
    }) {
        super::resolved_metadata::ensure_tracks_current(main_db).await?;
    }
    let mut all: bool = false;

    let mut artist_ids: Vec<i32> = vec![];
    let mut album_ids: Vec<i32> = vec![];
    let mut release_ids = Vec::new();
    let mut resolved_conditions = Vec::new();
    let mut genre_ids: Vec<i32> = vec![];
    let mut playlist_ids: Vec<i32> = vec![];
    let mut track_ids: Vec<i32> = vec![];
    let mut random_count: Vec<i32> = vec![];
    let mut directories_deep: Vec<String> = vec![];
    let mut directories_shallow: Vec<String> = vec![];
    let mut playback_queue: Option<bool> = None;
    let mut artist_page: Option<ArtistPageQuery> = None;

    let mut sort_track_number_asc: Option<bool> = None;
    let mut sort_last_modified_asc: Option<bool> = None;
    let mut sort_duration_asc: Option<bool> = None;
    let mut sort_playedthrough_asc: Option<bool> = None;
    let mut sort_skipped_asc: Option<bool> = None;

    let mut filter_liked: Option<bool> = None;
    let mut filter_cover_art: Option<bool> = None;
    let mut filter_analyzed: Option<bool> = None;
    let mut pipe_limit: Option<u64> = None;
    let mut pipe_recommend: Option<i32> = None;
    let mut semantic_plan = SemanticMixPlan::default();

    // Clauses other than the cover filter, which an artist page query may come with.
    let mut other_clauses = 0;
    for (operator, parameter) in queries {
        let query = super::browse::portable_clause(main_db, operator, parameter).await?;
        if try_parse_legacy_semantic_clause(&query.0, &query.1, &mut semantic_plan)? {
            other_clauses += 1;
            continue;
        }
        let parsed = QueryOperator::parse(&query.0, &query.1).map_err(ExpectedError::from)?;
        if parsed != QueryOperator::FilterWithCoverArt(true) {
            other_clauses += 1;
        }
        match parsed {
            QueryOperator::LibAll(is_all) => all = is_all,
            QueryOperator::LibArtist(id) => artist_ids.push(id),
            QueryOperator::LibArtistId(id) => resolved_conditions.push(artist_uuid_condition(id)),
            QueryOperator::LibAlbum(id) => album_ids.push(id),
            QueryOperator::LibRelease(id) => release_ids.push(id),
            QueryOperator::LibAlbumArtist(name) => {
                resolved_conditions.push(album_property_condition(AlbumProperty::Artist, &name))
            }
            QueryOperator::LibLabel(name) => {
                resolved_conditions.push(album_property_condition(AlbumProperty::Label, &name))
            }
            QueryOperator::LibGenre(id) => genre_ids.push(id),
            QueryOperator::LibPlaylist(id) => playlist_ids.push(id),
            QueryOperator::LibTrack(id) => track_ids.push(id),
            QueryOperator::LibRandom(count) => random_count.push(count),
            QueryOperator::LibQueue(enabled) => playback_queue = Some(enabled),
            QueryOperator::LibDirectoryDeep(dir) => directories_deep.push(dir),
            QueryOperator::LibDirectoryShallow(dir) => directories_shallow.push(dir),
            QueryOperator::LibArtistSection(artist, section) => {
                artist_page = Some(ArtistPageQuery::Section(artist, section));
            }
            QueryOperator::LibArtistTracks(artist) => {
                artist_page = Some(ArtistPageQuery::Tracks(artist));
            }
            QueryOperator::SortTrackNumber(asc) => sort_track_number_asc = Some(asc),
            QueryOperator::SortLastModified(asc) => sort_last_modified_asc = Some(asc),
            QueryOperator::SortDuration(asc) => sort_duration_asc = Some(asc),
            QueryOperator::SortPlayedthrough(asc) => sort_playedthrough_asc = Some(asc),
            QueryOperator::SortSkipped(asc) => sort_skipped_asc = Some(asc),
            QueryOperator::FilterLiked(liked) => filter_liked = Some(liked),
            QueryOperator::FilterWithCoverArt(cover_art) => filter_cover_art = Some(cover_art),
            QueryOperator::FilterAnalyzed(analyzed) => filter_analyzed = Some(analyzed),
            QueryOperator::FilterTone { axis, mode, value } => {
                semantic_plan.push_tone(axis, mode, value);
            }
            QueryOperator::FilterTag {
                kind,
                negated,
                term,
            } => {
                semantic_plan.push_tag(kind, negated, term, None);
            }
            QueryOperator::PipeLimit(limit) => pipe_limit = Some(limit),
            QueryOperator::PipeRecommend(recommend) => pipe_recommend = Some(recommend),
            QueryOperator::PipeStation(slug) => {
                let min_prob = default_station_threshold(&slug);
                semantic_plan.push_station(slug, min_prob);
            }
        }
    }

    if let Some(page) = artist_page {
        // An artist's page lists in its own order, so nothing else can be combined with it,
        // except the filter for songs with cover art.
        if other_clauses != 1 {
            return Err(ExpectedError::InvalidInput {
                detail: "an artist page query stands alone".to_owned(),
            }
            .into());
        }
        let cover_only = filter_cover_art == Some(true);
        return match page {
            ArtistPageQuery::Section(artist, section) => {
                artist_section_files(main_db, artist, section, cover_only, cursor, page_size).await
            }
            ArtistPageQuery::Tracks(artist) => {
                artist_track_files(main_db, artist, cover_only, cursor, page_size).await
            }
        };
    }

    if pipe_recommend.is_some() && !semantic_plan.is_empty() {
        return Err(ExpectedError::InvalidInput {
            detail: "pipe::recommend cannot be combined with Semantic Tone clauses".to_owned(),
        }
        .into());
    }

    semantic_plan.validate()?;

    if let Some(recommend_group) = pipe_recommend {
        if cursor > 0 {
            return Ok([].to_vec());
        }

        let has_acoustic = get_analyze_count(main_db).await? >= 1;
        let has_semantic =
            if recommend_group < 0 && roaming_options.engine != RoamingEngine::Acoustic {
                has_current_semantic_tone_analysis(main_db).await?
            } else {
                false
            };
        if !has_acoustic && !has_semantic {
            return Ok([].to_vec());
        }
        if recommend_group >= 0
            || roaming_options.engine == RoamingEngine::Acoustic
            || !has_semantic
        {
            filter_analyzed = Some(true);
        }
    }

    let only_one_playlist = artist_ids.is_empty()
        && album_ids.is_empty()
        && release_ids.is_empty()
        && resolved_conditions.is_empty()
        && track_ids.is_empty()
        && genre_ids.is_empty()
        && random_count.is_empty()
        && directories_deep.is_empty()
        && directories_shallow.is_empty()
        && playlist_ids.len() == 1;

    let only_playlist = if only_one_playlist {
        playlist_ids[0]
    } else {
        -1
    };

    let eligibility = mix_asset_eligibility(filter_liked, filter_cover_art, filter_analyzed);
    let mut query = media_files::Entity::find().filter(eligibility.clone());
    if !all {
        resolved_conditions.extend(
            release_ids
                .into_iter()
                .map(|id| release_condition(id, eligibility.clone())),
        );
    }

    // Create an OR condition to hold all the subconditions
    let mut or_condition = Condition::any();
    for condition in resolved_conditions {
        or_condition = or_condition.add(condition);
    }

    if !artist_ids.is_empty() {
        or_condition = or_condition.add(artist_condition(artist_ids));
    }

    if !album_ids.is_empty() {
        or_condition = or_condition.add(album_alias_condition(album_ids));
    }

    // Filter by genres_ids if provided
    add_subquery_filter!(
        or_condition,
        genre_ids,
        genres,
        media_file_genres::Entity,
        media_file_genres::Column::GenreUuid,
        media_file_genres::Column::TrackUuid
    );

    // Filter by playlist_ids if provided
    add_subquery_filter!(
        or_condition,
        playlist_ids.clone(),
        playlists,
        media_file_playlists::Entity,
        media_file_playlists::Column::PlaylistUuid,
        media_file_playlists::Column::TrackUuid
    );

    // Filter by track_ids if provided
    if !track_ids.is_empty() {
        let subquery = media_files::Entity::find()
            .select_only()
            .filter(media_files::Column::Id.is_in(track_ids.clone()))
            .column(media_files::Column::Id)
            .into_query();

        or_condition = or_condition
            .add(Expr::col((media_files::Entity, media_files::Column::Id)).in_subquery(subquery));
    }

    // Filter by directories if provided
    if directories_deep.iter().any(|dir| dir == "/") {
        // Every library-relative directory is within the root.
        all = true;
    } else if !directories_deep.is_empty() {
        let mut dir_conditions = Condition::any();
        for dir in directories_deep {
            let dir = dir.strip_prefix('/').unwrap_or(&dir);

            let descendants = LikeExpr::new(format!("{}/%", escape_like(dir))).escape(LIKE_ESCAPE);
            dir_conditions = dir_conditions.add(
                Expr::col(media_files::Column::Directory)
                    .eq(dir)
                    .or(Expr::col(media_files::Column::Directory).like(descendants)),
            );
        }
        or_condition = or_condition.add(dir_conditions);
    }

    // Filter by directories if provided
    if !directories_shallow.is_empty() {
        let mut dir_conditions = Condition::any();
        for dir in directories_shallow {
            let dir = dir.strip_prefix('/').unwrap_or(&dir);

            dir_conditions = dir_conditions.add(Expr::col(media_files::Column::Directory).eq(dir));
        }
        or_condition = or_condition.add(dir_conditions);
    }

    // Filter by random tracks if provided
    if !random_count.is_empty() {
        let order = match random_seed {
            Some(seed) => {
                // Both residues and their product fit in SQLite's signed integers.
                const PRIME: u64 = 2_147_483_647;
                let multiplier = ((seed >> 32) % (PRIME - 1) + 1) as i64;
                let offset = (seed % PRIME) as i64;
                let residue = column(media_files::Column::Id)
                    .mul(multiplier)
                    .add(offset)
                    .binary(BinOper::Mod, Expr::val(PRIME as i64));
                residue
                    .clone()
                    .mul(residue)
                    .binary(BinOper::Mod, Expr::val(PRIME as i64))
            }
            None => SimpleExpr::FunctionCall(Func::random()),
        };
        let subquery = media_files::Entity::find()
            .select_only()
            .order_by(order, Order::Asc)
            .order_by_asc(media_files::Column::Id)
            .limit(*random_count.iter().max().unwrap_or(&30) as u64)
            .column(media_files::Column::Id)
            .into_query();

        or_condition = or_condition
            .add(Expr::col((media_files::Entity, media_files::Column::Id)).in_subquery(subquery));
    }

    if let Some(queue_enabled) = playback_queue
        && queue_enabled
    {
        let subquery = media_files::Entity::find()
            .select_only()
            .filter(media_files::Column::Id.is_in(session_queue.to_vec()))
            .column(media_files::Column::Id)
            .into_query();

        or_condition = or_condition
            .add(Expr::col((media_files::Entity, media_files::Column::Id)).in_subquery(subquery));
    }

    if !all && (semantic_plan.is_empty() || !or_condition.is_empty()) {
        query = query.filter(or_condition);
    }

    if only_one_playlist {
        query = query
            .join(
                JoinType::LeftJoin,
                media_file_playlists::Relation::MediaFiles
                    .def()
                    .rev()
                    .on_condition(move |_left, right| {
                        Expr::col((right, media_file_playlists::Column::PlaylistUuid))
                            .in_subquery(
                                playlists::Entity::find()
                                    .select_only()
                                    .column(playlists::Column::SourceUuid)
                                    .filter(playlists::Column::Id.eq(only_playlist))
                                    .into_query(),
                            )
                            .into_condition()
                    }),
            )
            .column(media_file_playlists::Column::Position);
    }

    if !semantic_plan.is_empty() {
        let candidate_ids: Vec<i32> = query
            .clone()
            .select_only()
            .column(media_files::Column::Id)
            .distinct()
            .into_tuple::<i32>()
            .all(main_db)
            .await
            .with_context(|| "Failed to query candidate file ids for Semantic Tone")?;

        if candidate_ids.is_empty() {
            return Ok(vec![]);
        }

        let records = super::semantic_tone::load_current_semantic_tone_records_scoped(
            main_db,
            Some(&candidate_ids),
            semantic_plan.needs_embedding(),
        )
        .await?;
        if records.is_empty() {
            return Err(anyhow::anyhow!(
                "No current local semantic tone analysis records available for candidate tracks"
            ));
        }

        let mut scored: Vec<(i32, f64)> = Vec::new();
        for rec in &records {
            if let Some(score) = semantic_plan.evaluate(rec) {
                scored.push((rec.file_id, score));
            }
        }

        let has_explicit_sort = sort_track_number_asc.is_some()
            || sort_last_modified_asc.is_some()
            || sort_duration_asc.is_some()
            || sort_playedthrough_asc.is_some()
            || sort_skipped_asc.is_some();

        if has_explicit_sort {
            if scored.is_empty() {
                return Ok(vec![]);
            }
            let matched_ids: Vec<i32> = scored.into_iter().map(|(id, _)| id).collect();
            query = query.filter(media_files::Column::Id.is_in(matched_ids));
        } else {
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

            if let Some(limit) = pipe_limit {
                scored.truncate(limit as usize);
            }
            let ranked_ids: Vec<i32> = scored
                .into_iter()
                .skip(cursor)
                .take(page_size)
                .map(|(id, _)| id)
                .collect();

            if ranked_ids.is_empty() {
                return Ok(vec![]);
            }
            let files = media_files::Entity::find()
                .filter(media_files::Column::Id.is_in(ranked_ids.iter().copied()))
                .all(main_db)
                .await?;
            let by_id: HashMap<i32, media_files::Model> =
                files.into_iter().map(|m| (m.id, m)).collect();
            return Ok(ranked_ids
                .into_iter()
                .filter_map(|id| by_id.get(&id).cloned())
                .collect());
        }
    }

    if let Some(recommend_group) = pipe_recommend {
        apply_sorting_macro!(
            query,
            media_files::Column::LastModified,
            sort_last_modified_asc
        );
        apply_sorting_macro!(query, media_files::Column::Duration, sort_duration_asc);

        if let Some(asc) = sort_track_number_asc {
            query = query.order_by(
                catalog_track_number(),
                if asc { Order::Asc } else { Order::Desc },
            );
        }

        if let Some(asc) = sort_playedthrough_asc {
            query = query.order_by(
                statistics_sum(media_file_stats::Column::PlayedThrough),
                if asc { Order::Asc } else { Order::Desc },
            );
        }

        if let Some(asc) = sort_skipped_asc {
            query = query.order_by(
                statistics_sum(media_file_stats::Column::Skipped),
                if asc { Order::Asc } else { Order::Desc },
            );
        }

        if let Some(query_limit) = pipe_limit {
            query = query.limit(query_limit);
        }

        let candidate_file_ids = query
            .select_only()
            .column(media_files::Column::Id)
            .distinct()
            .into_tuple::<i32>()
            .all(main_db)
            .await
            .with_context(|| "Failed to query file ids for recommendation")?;

        if candidate_file_ids.is_empty() {
            return Ok([].to_vec());
        }

        let recommend_n = pipe_limit.unwrap_or(30) as usize;

        let file_ids = if recommend_group >= 0 {
            let virtual_point: [f32; 61] = get_percentile_analysis_result(
                main_db,
                1.0 / (9 + 2) as f64 * (recommend_group + 1) as f64,
            )
            .await
            .with_context(|| "Failed to query percentile data")?;

            recommendation_file_ids(
                get_recommendation_by_parameter(recommend_db, virtual_point, recommend_n)
                    .with_context(|| "Failed to get recommendation by parameters"),
            )?
        } else {
            roam_from_anchor(
                main_db,
                recommend_db,
                &candidate_file_ids,
                session_queue,
                recommend_n,
                roaming_options,
            )
            .await
            .with_context(|| "Failed to compute anchored roaming recommendations")?
            .file_ids
        };

        let media_files = media_files::Entity::find()
            .filter(media_files::Column::Id.is_in(file_ids.iter().copied()))
            .filter(not_verified_duplicate())
            .all(main_db)
            .await?;

        // Create a hash map to store files by their ID
        let file_map: collections::HashMap<i32, _> = media_files
            .into_iter()
            .map(|file| (file.id, file))
            .collect();

        // Reorder files according to the order of file_ids
        let files_by_recommendation = file_ids
            .clone()
            .into_iter()
            .filter_map(|id| file_map.get(&id).cloned())
            .collect::<Vec<_>>();

        let sorted_files = sort_media_files(files_by_recommendation, &track_ids);

        return Ok(sorted_files);
    }

    if only_one_playlist {
        query = query.order_by(media_file_playlists::Column::Position, Order::Asc);
    }

    if let Some(asc) = sort_track_number_asc {
        query = query.order_by(
            catalog_track_number(),
            if asc { Order::Asc } else { Order::Desc },
        );
    }

    if let Some(asc) = sort_last_modified_asc {
        query = query.order_by(
            media_files::Column::LastModified,
            if asc { Order::Asc } else { Order::Desc },
        );
    }

    if let Some(asc) = sort_duration_asc {
        query = query.order_by(
            media_files::Column::Duration,
            if asc { Order::Asc } else { Order::Desc },
        );
    }

    if let Some(asc) = sort_playedthrough_asc {
        query = query.order_by(
            statistics_sum(media_file_stats::Column::PlayedThrough),
            if asc { Order::Asc } else { Order::Desc },
        );
    }

    if let Some(asc) = sort_skipped_asc {
        query = query.order_by(
            statistics_sum(media_file_stats::Column::Skipped),
            if asc { Order::Asc } else { Order::Desc },
        );
    }

    if let Some(limit) = pipe_limit
        && cursor as u64 >= limit
    {
        return Ok(vec![]);
    }

    let final_page_size = if let Some(limit) = pipe_limit {
        cmp::min(limit - cursor as u64, page_size as u64)
    } else {
        page_size as u64
    };

    query = query.order_by_asc(media_files::Column::Id);

    let sorted_files = if track_ids.is_empty() {
        query
            .offset(Some(cursor as u64))
            .limit(final_page_size)
            .all(main_db)
            .await?
    } else {
        let media_files = query.all(main_db).await?;
        let mut sorted = sort_media_files(media_files, &track_ids);
        if let Some(limit) = pipe_limit {
            sorted.truncate(limit as usize);
        }
        sorted
            .into_iter()
            .skip(cursor)
            .take(final_page_size as usize)
            .collect()
    };

    log::debug!(
        "query_mix_media_files: returning {} media files",
        sorted_files.len()
    );

    Ok(sorted_files)
}

fn recommendation_file_ids(recommendations: Result<Vec<(u32, f32)>>) -> Result<Vec<i32>> {
    Ok(recommendations?
        .into_iter()
        .map(|(file_id, _)| file_id as i32)
        .collect())
}

/// Query parameters resolved for this device. Missing targets remain identifiable.
#[derive(Clone, Debug)]
pub struct MixQueryView {
    pub clause_id: Uuid,
    pub operator: String,
    pub parameter: String,
    pub target_uuid: Option<Uuid>,
    pub available: bool,
}
// A stored or synced clause keeps its operator as text, because changing that changes the sync
// journal format. This is where the text becomes a `MixOperator` for the storage code.
fn stored_operator(text: &str) -> Result<MixOperator, ExpectedError> {
    MixOperator::from_syntax(text).map_err(|error| ExpectedError::InvalidInput {
        detail: error.to_string(),
    })
}

pub async fn query_views_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    mix_uuid: &str,
) -> Result<Vec<MixQueryView>> {
    use crate::sync::model::RuneModel;
    use sea_orm::{QueryOrder, QuerySelect};
    use sync::protocol::SyncModel;
    let rows = mix_queries::Entity::find()
        .filter(mix_queries::Column::MixUuid.eq(mix_uuid))
        .order_by_asc(mix_queries::Column::Position)
        .limit(129)
        .all(db)
        .await?;
    anyhow::ensure!(rows.len() <= 128, "mix exceeds clause limit");
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let target = row
            .target_uuid
            .as_deref()
            .map(str::parse::<Uuid>)
            .transpose()?;
        let operator = stored_operator(&row.operator)?;
        let (parameter, available) = if let Some(target_kind) = operator.target_collection() {
            let id = target.context("mix reference missing UUID")?;
            let collection = RuneModel::collection_from_tag(target_kind.tag())
                .context("unregistered mix reference")?;
            let local = RuneModel::local_id_on(db, &protocol::ObjectKey { collection, id }).await?;
            (
                local.map_or_else(|| id.to_string(), |id| id.to_string()),
                local.is_some(),
            )
        } else if operator.is_directory() {
            (
                row.local_directory.clone().unwrap_or_default(),
                row.local_directory.is_some(),
            )
        } else {
            (row.parameter, true)
        };
        result.push(MixQueryView {
            clause_id: row.source_uuid.parse()?,
            operator: row.operator,
            parameter,
            target_uuid: target,
            available,
        });
    }
    Ok(result)
}
pub async fn executable_queries_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    mix_uuid: &str,
) -> Result<Vec<(String, String)>> {
    let views = query_views_on(db, mix_uuid).await?;
    anyhow::ensure!(
        views.iter().all(|view| view.available),
        "mix has unresolved references or unbound directories"
    );
    Ok(views
        .into_iter()
        .map(|view| (view.operator, view.parameter))
        .collect())
}

/// Resolve API row numbers once, then reconcile the complete ordered UUID list.
async fn replace_queries_on(
    tx: &DatabaseTransaction,
    mix_uuid: &str,
    queries: Vec<(String, String)>,
    group: i32,
) -> Result<()> {
    use crate::sync::model::{MixClause, MixClauseMap};
    use sync_orm::owned_list::{ListBudget, OwnedListPolicy};
    type Clauses = OwnedListPolicy<mix_queries::Entity, MixClauseMap>;
    anyhow::ensure!(queries.len() <= 128, "mix exceeds clause limit");
    let owner = [mix_uuid.to_owned().into()];
    let previous = Clauses::read_on(tx, &owner, Clauses::read_ceiling()).await?;
    let views = query_views_on(tx, mix_uuid).await?;
    let mut used = HashSet::new();
    let mut incoming = Vec::with_capacity(queries.len());
    let mut directories = Vec::new();
    for (position, (operator, parameter)) in queries.into_iter().enumerate() {
        let (operator, parameter) = super::browse::portable_clause(tx, operator, parameter).await?;
        let kind = mix_clause_operator(&operator)?;
        let target = resolve_target_on(tx, kind, &parameter).await?;
        let directory = kind.is_directory();
        let portable = if target.is_some() || directory {
            String::new()
        } else {
            parameter.clone()
        };
        let retained = previous
            .iter()
            .find(|clause| {
                !used.contains(&clause.id)
                    && clause.operator == operator
                    && clause.parameter == portable
                    && clause.target_uuid == target
                    && (!directory
                        || views
                            .iter()
                            .any(|view| view.clause_id == clause.id && view.parameter == parameter))
            })
            .or_else(|| {
                previous.get(position).filter(|clause| {
                    directory && clause.operator == operator && !used.contains(&clause.id)
                })
            });
        let id = retained.map_or_else(Uuid::new_v4, |clause| clause.id);
        used.insert(id);
        if directory {
            directories.push((id, parameter));
        }
        incoming.push(MixClause {
            id,
            position: i32::try_from(position)?,
            operator,
            parameter: portable,
            target_uuid: target,
            group,
        });
    }
    Clauses::prepare_on(
        tx,
        &owner,
        &incoming,
        ListBudget {
            max_reads: 129,
            max_mutations: 384,
        },
    )
    .await?
    .apply_on(tx)
    .await?;
    for (id, directory) in directories {
        mix_queries::Entity::update_many()
            .col_expr(
                mix_queries::Column::LocalDirectory,
                Expr::value(Some(directory)),
            )
            .filter(mix_queries::Column::SourceUuid.eq(id.to_string()))
            .filter(mix_queries::Column::MixUuid.eq(mix_uuid))
            .exec(tx)
            .await?;
    }
    Ok(())
}
async fn resolve_target_on(
    tx: &DatabaseTransaction,
    operator: MixOperator,
    parameter: &str,
) -> Result<Option<Uuid>> {
    use crate::sync::model::RuneModel;
    use sync::SyncModel;
    let Some(target_kind) = operator.target_collection() else {
        return Ok(None);
    };
    let tag = target_kind.tag();
    if let Ok(id) = parameter.parse::<Uuid>() {
        return Ok(Some(id));
    }
    let local = parameter.parse::<i64>().context("invalid mix reference")?;
    let collection = RuneModel::collection_from_tag(tag).context("unregistered mix reference")?;
    Ok(Some(
        RuneModel::source_uuid_on(tx, &collection, local)
            .await?
            .ok_or(ExpectedError::NotFound {
                what: "mix reference",
            })?,
    ))
}
/// The operator of a clause a mix is given. A mix is synced by what it names, so other devices
/// play it too. The lists of an artist's page name sections a device derives from its own tags
/// and play counts, which another device may not share or may not know, so a mix cannot hold
/// them, as an offline rule cannot.
fn mix_clause_operator(text: &str) -> Result<MixOperator, ExpectedError> {
    let operator = stored_operator(text)?;
    if matches!(
        operator,
        MixOperator::LibArtistSection | MixOperator::LibArtistTracks
    ) {
        return Err(ExpectedError::InvalidInput {
            detail: format!("mix query operator `{text}` only lists an artist's page"),
        });
    }
    Ok(operator)
}
async fn add_query_on(
    tx: &DatabaseTransaction,
    mix_uuid: &str,
    operator: String,
    parameter: String,
) -> Result<mix_queries::Model> {
    use crate::sync::model::{MixClause, MixClauseMap};
    use sync_orm::owned_list::{ListBudget, OwnedListPolicy};
    type Clauses = OwnedListPolicy<mix_queries::Entity, MixClauseMap>;
    let views = query_views_on(tx, mix_uuid).await?;
    let (operator, parameter) = super::browse::portable_clause(tx, operator, parameter).await?;
    let kind = mix_clause_operator(&operator)?;
    let directory = kind.is_directory();
    let existing = views.iter().find(|view| {
        view.operator == operator && view.parameter == parameter && (!directory || view.available)
    });
    let id = if let Some(existing) = existing {
        existing.clause_id
    } else {
        let owner = [mix_uuid.to_owned().into()];
        let mut clauses = Clauses::read_on(tx, &owner, Clauses::read_ceiling()).await?;
        anyhow::ensure!(clauses.len() < 128, "mix exceeds clause limit");
        let id = Uuid::new_v4();
        let target = resolve_target_on(tx, kind, &parameter).await?;
        clauses.push(MixClause {
            id,
            position: i32::try_from(clauses.len())?,
            operator,
            parameter: if target.is_some() || directory {
                String::new()
            } else {
                parameter.clone()
            },
            target_uuid: target,
            group: 0,
        });
        Clauses::prepare_on(
            tx,
            &owner,
            &clauses,
            ListBudget {
                max_reads: 129,
                max_mutations: 384,
            },
        )
        .await?
        .apply_on(tx)
        .await?;
        if directory {
            mix_queries::Entity::update_many()
                .col_expr(
                    mix_queries::Column::LocalDirectory,
                    Expr::value(Some(parameter)),
                )
                .filter(mix_queries::Column::SourceUuid.eq(id.to_string()))
                .filter(mix_queries::Column::MixUuid.eq(mix_uuid))
                .exec(tx)
                .await?;
        }
        id
    };
    mix_queries::Entity::find()
        .filter(mix_queries::Column::SourceUuid.eq(id.to_string()))
        .filter(mix_queries::Column::MixUuid.eq(mix_uuid))
        .one(tx)
        .await?
        .context("mix clause disappeared")
}

#[cfg(test)]
mod recommendation_failure_tests {
    use super::recommendation_file_ids;

    #[test]
    fn recommendation_lookup_failure_is_propagated() {
        let result = recommendation_file_ids(Err(anyhow::anyhow!("injected lookup failure")));
        assert!(result.is_err());
    }
}

#[cfg(test)]
mod query_plan_tests {
    use super::*;
    use crate::test_fixtures::fixtures;
    use sea_orm::{ConnectionTrait, Database, Statement};

    async fn plan_of(query: &SelectStatement) -> Vec<String> {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        fixtures::migrate(&db, Uuid::new_v4()).await.unwrap();
        let statement = db.get_database_backend().build(query);
        db.query_all_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            format!("EXPLAIN QUERY PLAN {}", statement.sql),
            statement
                .values
                .unwrap_or_else(|| sea_orm::Values(Vec::new())),
        ))
        .await
        .unwrap()
        .iter()
        .map(|row| row.try_get::<String>("", "detail").unwrap())
        .collect()
    }

    #[tokio::test]
    async fn artist_credits_are_located_by_the_scope_artist_index() {
        let query = Query::select()
            .column(media_files::Column::Id)
            .from(media_files::Entity)
            .and_where(artist_uuid_condition(Uuid::nil()))
            .to_owned();
        let plan = plan_of(&query).await;
        assert!(
            plan.iter()
                .any(|detail| detail.contains("music_metadata_credits_scope_artist")),
            "{plan:?}"
        );
        assert!(
            plan.iter()
                .any(|detail| detail.contains("music_metadata_recording_credits_artist")),
            "{plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|detail| detail.contains("SCAN music_metadata_credits")),
            "{plan:?}"
        );
    }

    #[tokio::test]
    async fn album_membership_reads_both_branches_by_index() {
        let query = Query::select()
            .column(media_files::Column::Id)
            .from(media_files::Entity)
            .and_where(album_alias_condition(vec![1]))
            .to_owned();
        let plan = plan_of(&query).await;
        assert!(
            !plan
                .iter()
                .any(|detail| detail.contains("SCAN music_metadata_audio")),
            "{plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|detail| detail.contains("SCAN music_metadata_discs")),
            "{plan:?}"
        );
    }

    #[tokio::test]
    async fn the_liked_filter_uses_the_partial_likes_index() {
        let query = media_files::Entity::find()
            .filter(mix_asset_eligibility(Some(true), None, None))
            .into_query();
        let plan = plan_of(&query).await;
        assert!(
            plan.iter()
                .any(|detail| detail.contains("idx_media_file_likes_liked")),
            "{plan:?}"
        );
    }
}
