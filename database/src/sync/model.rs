//! Rune source-row declarations and pure portable value conversions.

use crate::actions::{
    file::validate_digest,
    resolved_metadata::{
        lifecycle::{BrowseKind, allocate_handle},
        project_synced_track, synced,
    },
};
use crate::entities::*;
use chrono::Timelike;
use migration::catalog_identity::{self, ParentKind};
use rust_decimal::Decimal;
use sea_orm::sea_query;
use sea_orm::{
    ColumnTrait, Condition, DatabaseTransaction, DbErr, EntityTrait, QuerySelect, Value,
    sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use sync_orm::row_policy::{BinaryValue, FieldCodec, RowView};
use uuid::Uuid;

/// Maximum fingerprint size included in synchronization.
pub const MAX_PORTABLE_FINGERPRINT_BYTES: usize = 32768;

/// Metadata describing a blob; the sync engine does not transfer its bytes.
/// The digest is an opaque, nonempty string of at most 256 UTF-8 bytes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BlobRef {
    pub digest: String,
    pub size: u64,
}
/// Canonical decimal seconds, preserving the source precision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DurationValue(rust_decimal::Decimal);
impl TryFrom<String> for DurationValue {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let decimal: rust_decimal::Decimal = value
            .parse()
            .map_err(|error: rust_decimal::Error| error.to_string())?;
        if decimal.is_sign_negative() || decimal.normalize().to_string() != value {
            return Err("duration must be nonnegative canonical decimal seconds".into());
        }
        Ok(Self(decimal))
    }
}
impl From<DurationValue> for String {
    fn from(value: DurationValue) -> Self {
        value.0.normalize().to_string()
    }
}
impl FieldCodec for DurationValue {
    fn from_column(value: Value) -> Result<Self, DbErr> {
        let decimal = <rust_decimal::Decimal as sea_query::ValueType>::try_from(value)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        if decimal.is_sign_negative() {
            return Err(DbErr::Custom("negative duration".into()));
        }
        Ok(Self(decimal.normalize()))
    }
    fn to_column(&self) -> Value {
        self.0.into()
    }
    fn sample() -> Value {
        Decimal::ZERO.into()
    }
}

/// Finite f32 values represented exactly; zero has a single representation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ScoreValue(pub u32);
impl FieldCodec for ScoreValue {
    fn from_column(value: Value) -> Result<Self, DbErr> {
        let score = <f32 as sea_query::ValueType>::try_from(value)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let value = Self(if score == 0.0 { 0 } else { score.to_bits() });
        value.validate()?;
        Ok(value)
    }
    fn to_column(&self) -> Value {
        f32::from_bits(self.0).into()
    }
    fn sample() -> Value {
        0.0_f32.into()
    }
    fn validate(&self) -> Result<(), DbErr> {
        if !f32::from_bits(self.0).is_finite() || self.0 == (-0.0_f32).to_bits() {
            Err(DbErr::Custom(
                "similarity must be finite with canonical zero".into(),
            ))
        } else {
            Ok(())
        }
    }
}
fn validate_blob(hash: Option<&str>, size: Option<i64>) -> Result<(), DbErr> {
    match (hash, size) {
        (None, None) => Ok(()),
        (Some(hash), Some(size)) if size >= 0 => {
            validate_digest(hash).map_err(|error| DbErr::Custom(error.to_string()))
        }
        _ => Err(DbErr::Custom(
            "content digest and nonnegative length must be present together".into(),
        )),
    }
}
fn validate_provenance(
    algorithm: Option<&str>,
    configuration: Option<&str>,
    format: Option<i32>,
) -> Result<(), DbErr> {
    if [algorithm, configuration]
        .into_iter()
        .flatten()
        .any(|value| value.is_empty() || value.len() > 256)
        || format.is_some_and(|value| value < 0)
    {
        return Err(DbErr::Custom("invalid analysis provenance".into()));
    }
    Ok(())
}

async fn project_track_evidence<E: EntityTrait, T>(
    db: &DatabaseTransaction,
    id: Uuid,
    _before: Option<&RowView<E>>,
    _after: Option<&T>,
) -> Result<(), DbErr> {
    project_synced_track(db, id).await
}

async fn project_track_row_evidence(
    db: &DatabaseTransaction,
    id: Uuid,
    before: Option<&RowView<media_files::Entity>>,
    after: Option<&Track>,
) -> Result<(), DbErr> {
    if let (Some(before), Some(value)) = (before, after)
        && before.read::<bool>(media_files::Column::LocalAvailable)?
        && (value.content_hash.is_none()
            || (before.read::<Option<String>>(media_files::Column::ContentHash)?
                == value.content_hash
                && before.read::<Option<i64>>(media_files::Column::ContentSize)?
                    == value.content_size))
    {
        return Ok(());
    }
    project_synced_track(db, id).await
}

sync_orm::owned_list_mapping! { pub struct MetadataTag, MetadataMap for source_tags::Entity {
    max_items: synced::TAG_LIMIT as u32,
    owners: [source_tags::Column::FileId], constants: {},
    key: id: Uuid => source_tags::Column::SourceUuid,
    fields: {
        position: i32 => source_tags::Column::Position,
        key: String => source_tags::Column::MetaKey,
        value: String => source_tags::Column::MetaValue,
    },
    defaults: {},
    order: position => source_tags::Column::Position,
    limits: { position => (0, synced::TAG_LIMIT as i128 - 1), key => (0, 256), value => (0, synced::TAG_BYTES as i128) },
} }
sync_orm::owned_list_mapping! { pub struct MixClause, MixClauseMap for mix_queries::Entity {
    max_items: 128,
    owners: [mix_queries::Column::MixUuid], constants: {},
    key: id: Uuid => mix_queries::Column::SourceUuid,
    fields: {
        position: i32 => mix_queries::Column::Position,
        operator: String => mix_queries::Column::Operator,
        parameter: String => mix_queries::Column::Parameter,
        target_uuid: Option<Uuid> => mix_queries::Column::TargetUuid,
        group: i32 => mix_queries::Column::Group,
    },
    defaults: { mix_queries::Column::LocalDirectory => None::<String> },
    order: position => mix_queries::Column::Position,
    reference_targets: ["tracks", "albums", "artists", "genres", "playlists"],
    reference_values: |value: &MixClause| {
        crate::mix_operator::MixOperator::from_syntax(&value.operator).ok().and_then(|operator| operator.target_collection()).map(|target| target.tag()).zip(value.target_uuid).into_iter().collect::<Vec<_>>()
    },
    limits: { position => (0, 127), operator => (1, 128), parameter => (0, 256) },
    validate: validate_mix_clause,
} }
fn validate_mix_clause(value: &MixClause) -> Result<(), DbErr> {
    use crate::mix_operator::{MixOperator, ParameterKind, ToneMode, is_valid_station_slug};
    let operator = MixOperator::from_syntax(&value.operator)
        .map_err(|error| DbErr::Custom(error.to_string()))?;
    // A mix holds no list of an artist's page, see `actions::mixes`.
    let artist_page = matches!(
        operator,
        MixOperator::LibArtistSection | MixOperator::LibArtistTracks
    );
    let valid = match operator.parameter_kind() {
        _ if artist_page => false,
        ParameterKind::Reference(_) => value.target_uuid.is_some() && value.parameter.is_empty(),
        ParameterKind::Directory => value.target_uuid.is_none() && value.parameter.is_empty(),
        ParameterKind::Uuid => {
            value.target_uuid.is_none() && value.parameter.parse::<Uuid>().is_ok()
        }
        ParameterKind::Text => value.target_uuid.is_none() && !value.parameter.trim().is_empty(),
        ParameterKind::Station => {
            let trimmed = value.parameter.trim();
            value.target_uuid.is_none() && !trimmed.is_empty() && is_valid_station_slug(trimmed)
        }
        ParameterKind::Float => {
            value.target_uuid.is_none()
                && value.parameter.parse::<f64>().is_ok_and(|number| {
                    number.is_finite()
                        && (!matches!(
                            operator,
                            MixOperator::FilterTone {
                                mode: ToneMode::Sigma,
                                ..
                            }
                        ) || number > 0.0)
                })
        }
        ParameterKind::ArtistSection => false,
        ParameterKind::Flag => {
            value.target_uuid.is_none() && matches!(value.parameter.as_str(), "true" | "false")
        }
        ParameterKind::Number => {
            value.target_uuid.is_none()
                && value
                    .parameter
                    .parse::<i32>()
                    .is_ok_and(|number| number.to_string() == value.parameter)
        }
        ParameterKind::Limit => {
            value.target_uuid.is_none()
                && value
                    .parameter
                    .parse::<u64>()
                    .is_ok_and(|number| number.to_string() == value.parameter)
        }
    };
    if valid {
        Ok(())
    } else {
        Err(DbErr::Custom("invalid mix clause".into()))
    }
}
fn search_index_owner_filter(owner: &[sea_orm::Value]) -> Option<sea_orm::sea_query::Expr> {
    use crate::actions::search::fts5_owner_match;
    match owner {
        [
            sea_orm::Value::String(Some(key)),
            sea_orm::Value::String(Some(entry_type)),
        ] => fts5_owner_match(key, entry_type),
        _ => None,
    }
}
sync_orm::derived_effect_mapping! { pub struct SearchDocument, SearchMap for search_index::Entity {
    max_items: 64,
    owners: [search_index::Column::Key, search_index::Column::EntryType], constants: {},
    fields: { text: Option<String> => search_index::Column::Doc },
    defaults: { search_index::Column::Id => "" },
    extra_filter: search_index_owner_filter,
} }
fn search_documents(name: Option<&str>) -> Result<Vec<SearchDocument>, DbErr> {
    Ok(name
        .into_iter()
        .flat_map(|name| [name.to_owned(), deunicode::deunicode(name)])
        .map(|text| SearchDocument { text: Some(text) })
        .collect())
}

/// Tag keys whose values make a track findable beyond its title.
const TRACK_SEARCH_KEYS: &[&str] = &[
    "artist",
    "album_artist",
    "album",
    "ident_isrc",
    "ident_catalog_number",
    "track_subtitle",
    "disc_subtitle",
    "label",
    "genre",
];
/// Upper bound on indexed texts per track, keeping the derived effect within its declared bound.
const TRACK_SEARCH_TEXT_LIMIT: usize = 32;

pub(crate) fn track_search_texts(metadata: &[MetadataTag], filename: &str) -> Vec<String> {
    let title = metadata
        .iter()
        .find(|tag| tag.key == "track_title")
        .map(|tag| tag.value.as_str())
        .or_else(|| (!filename.is_empty()).then_some(filename));
    let mut texts: Vec<String> = title.into_iter().map(str::to_owned).collect();
    for tag in metadata {
        if texts.len() >= TRACK_SEARCH_TEXT_LIMIT {
            break;
        }
        if TRACK_SEARCH_KEYS.contains(&tag.key.as_str()) && !tag.value.trim().is_empty() {
            texts.push(tag.value.clone());
        }
    }
    texts
}

fn search_documents_many(texts: Vec<String>) -> Result<Vec<SearchDocument>, DbErr> {
    Ok(texts
        .into_iter()
        .flat_map(|text| [text.clone(), deunicode::deunicode(&text)])
        .map(|text| SearchDocument { text: Some(text) })
        .collect())
}

async fn allocate_album_handle(
    tx: &DatabaseTransaction,
    id: Uuid,
    _: Option<&RowView<portable_albums::Entity>>,
    value: Option<&Album>,
) -> Result<(), DbErr> {
    if value.is_some() {
        allocate_handle(tx, BrowseKind::Album, &id.to_string()).await?;
    }
    Ok(())
}

async fn allocate_artist_handle(
    tx: &DatabaseTransaction,
    id: Uuid,
    _: Option<&RowView<portable_artists::Entity>>,
    value: Option<&Artist>,
) -> Result<(), DbErr> {
    if value.is_some() {
        allocate_handle(tx, BrowseKind::Artist, &id.to_string()).await?;
    }
    Ok(())
}

fn is_ascii_slug(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn is_valid_ymd(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
        && chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()
}

fn json_nesting_depth(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Object(map) => {
            1 + map.values().map(json_nesting_depth).max().unwrap_or(0)
        }
        serde_json::Value::Array(items) => {
            1 + items.iter().map(json_nesting_depth).max().unwrap_or(0)
        }
        _ => 0,
    }
}

fn validate_playback_history_event(
    _id: Uuid,
    value: Option<&PlaybackHistoryEvent>,
) -> Result<(), DbErr> {
    let Some(value) = value else {
        return Ok(());
    };
    if !is_ascii_slug(&value.media_source_kind)
        || !is_ascii_slug(&value.outcome)
        || !is_ascii_slug(&value.source_context)
    {
        return Err(DbErr::Custom(
            "playback history slug fields must be 1..=32 ASCII [a-z0-9_]".into(),
        ));
    }
    if !is_valid_ymd(&value.local_date) {
        return Err(DbErr::Custom(
            "playback history local_date must be a valid YYYY-MM-DD date".into(),
        ));
    }
    let started = chrono::DateTime::parse_from_rfc3339(&value.started_at)
        .map_err(|error| DbErr::Custom(format!("invalid playback history started_at: {error}")))?;
    let ended = chrono::DateTime::parse_from_rfc3339(&value.ended_at)
        .map_err(|error| DbErr::Custom(format!("invalid playback history ended_at: {error}")))?;
    if ended < started {
        return Err(DbErr::Custom(
            "playback history ended_at must not precede started_at".into(),
        ));
    }
    if !(-720..=840).contains(&value.local_tz_offset_min) {
        return Err(DbErr::Custom(
            "playback history local_tz_offset_min must be in -720..=840".into(),
        ));
    }
    let started_offset_sec = started.offset().local_minus_utc();
    if started_offset_sec != 0 && started_offset_sec != value.local_tz_offset_min * 60 {
        return Err(DbErr::Custom(
            "playback history started_at offset must be UTC or match local_tz_offset_min".into(),
        ));
    }
    if !(0..=23).contains(&value.local_hour) {
        return Err(DbErr::Custom(
            "playback history local_hour must be in 0..=23".into(),
        ));
    }
    let tz = chrono::FixedOffset::east_opt(value.local_tz_offset_min * 60).ok_or_else(|| {
        DbErr::Custom("playback history local_tz_offset_min is out of range".into())
    })?;
    let local_started = started.with_timezone(&tz);
    let expected_date = local_started.format("%Y-%m-%d").to_string();
    if value.local_date != expected_date {
        return Err(DbErr::Custom(
            "playback history local_date must match started_at in local_tz_offset_min".into(),
        ));
    }
    if value.local_hour != local_started.hour() as i32 {
        return Err(DbErr::Custom(
            "playback history local_hour must match started_at in local_tz_offset_min".into(),
        ));
    }
    if value.listened_ms < 0 || value.track_duration_ms < 0 {
        return Err(DbErr::Custom(
            "playback history durations must be non-negative".into(),
        ));
    }
    if value.snap_title.len() > 256 || value.snap_artist.len() > 256 || value.snap_album.len() > 256
    {
        return Err(DbErr::Custom(
            "playback history snapshot metadata exceeds 256 bytes".into(),
        ));
    }
    if let Some(ext) = value.ext_json.as_deref() {
        if ext.len() > 2048 {
            return Err(DbErr::Custom(
                "playback history ext_json exceeds 2048 bytes".into(),
            ));
        }
        let parsed: serde_json::Value = serde_json::from_str(ext).map_err(|error| {
            DbErr::Custom(format!("invalid playback history ext_json: {error}"))
        })?;
        if !parsed.is_object() {
            return Err(DbErr::Custom(
                "playback history ext_json must be a JSON object".into(),
            ));
        }
        if json_nesting_depth(&parsed) > 4 {
            return Err(DbErr::Custom(
                "playback history ext_json nesting depth exceeds 4".into(),
            ));
        }
        let canonical = serde_json::to_string(&parsed).map_err(|error| {
            DbErr::Custom(format!(
                "failed to canonicalize playback history ext_json: {error}"
            ))
        })?;
        if canonical != ext {
            return Err(DbErr::Custom(
                "playback history ext_json must be canonical compact JSON with sorted keys".into(),
            ));
        }
    }
    Ok(())
}

async fn mark_history_dirty_date(
    tx: &DatabaseTransaction,
    _id: Uuid,
    before: Option<&RowView<playback_history_events::Entity>>,
    value: Option<&PlaybackHistoryEvent>,
) -> Result<(), DbErr> {
    let before_date = match before {
        Some(row) => Some(row.read::<String>(playback_history_events::Column::LocalDate)?),
        None => None,
    };
    let before_session_id = match before {
        Some(row) => Some(row.read::<String>(playback_history_events::Column::SessionId)?),
        None => None,
    };
    let after_date = value.map(|entry| entry.local_date.as_str());
    let mut dirty_dates: Vec<String> = Vec::new();
    if let Some(date) = before_date.as_deref() {
        dirty_dates.push(date.to_owned());
    }
    if let Some(date) = after_date
        && before_date.as_deref() != Some(date)
    {
        dirty_dates.push(date.to_owned());
    }
    if let Some(sid) = before_session_id.as_deref()
        && let Some(session_date) = history_sessions::Entity::find_by_id(sid.to_owned())
            .select_only()
            .column(history_sessions::Column::LocalDate)
            .into_tuple::<String>()
            .one(tx)
            .await?
        && !dirty_dates.iter().any(|d| d == &session_date)
    {
        dirty_dates.push(session_date);
    }
    for date in dirty_dates {
        history_dirty_dates::Entity::insert(history_dirty_dates::ActiveModel {
            local_date: sea_orm::Set(date),
        })
        .on_conflict(
            sea_query::OnConflict::column(history_dirty_dates::Column::LocalDate)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(tx)
        .await?;
    }
    Ok(())
}

sync_orm::row_policies! {
    pub RuneModel,
    Collection,
    Payload {
        model: "rune.library",
        schema: "3",
        collections: {
            Albums => {
                tag: "albums",
                entity: portable_albums::Entity,
                value: Album,
                mapping: AlbumMap,
                policy: {
                    uuid: portable_albums::Column::SourceUuid,
                    fields: {
                        name: String => portable_albums::Column::Name,
                        group: String => portable_albums::Column::Group
                    },
                    defaults: {},
                    effects: {
                        search => {
                            entity: search_index::Entity,
                            mapping: SearchMap,
                            owner: |row: &RowView<portable_albums::Entity>| -> Result<Vec<Value>, DbErr> {
                                Ok(vec![Some(row.read::<i32>(portable_albums::Column::Id)?.to_string()).into(), Some("album".to_owned()).into()])
                            },
                            derive: |_: &RowView<portable_albums::Entity>, value: Option<&Album>| search_documents(value.map(|value| value.name.as_str())),
                        }
                    },
                    after_project: { run: allocate_album_handle, reads: 1, mutations: 1 },
                    limits: {
                        name => (0, 16384),
                        group => (0, 16384)
                    },
                    identity: |value: &Album| -> Result<Uuid, DbErr> {
                        Ok(catalog_identity::parent(ParentKind::Album, &value.name))
                    },
                }
            },
            Artists => {
                tag: "artists",
                entity: portable_artists::Entity,
                value: Artist,
                mapping: ArtistMap,
                policy: {
                    uuid: portable_artists::Column::SourceUuid,
                    fields: {
                        name: String => portable_artists::Column::Name,
                        group: String => portable_artists::Column::Group
                    },
                    defaults: {},
                    effects: {
                        search => {
                            entity: search_index::Entity,
                            mapping: SearchMap,
                            owner: |row: &RowView<portable_artists::Entity>| -> Result<Vec<Value>, DbErr> {
                                Ok(vec![Some(row.read::<i32>(portable_artists::Column::Id)?.to_string()).into(), Some("artist".to_owned()).into()])
                            },
                            derive: |_: &RowView<portable_artists::Entity>, value: Option<&Artist>| search_documents(value.map(|value| value.name.as_str())),
                        }
                    },
                    after_project: { run: allocate_artist_handle, reads: 1, mutations: 1 },
                    limits: {
                        name => (0, 16384),
                        group => (0, 16384)
                    },
                    identity: |value: &Artist| -> Result<Uuid, DbErr> {
                        Ok(catalog_identity::parent(ParentKind::Artist, &value.name))
                    },
                }
            },
            Genres => {
                tag: "genres",
                entity: genres::Entity,
                value: Genre,
                mapping: GenreMap,
                policy: {
                    uuid: genres::Column::SourceUuid,
                    fields: {
                        name: String => genres::Column::Name,
                        group: String => genres::Column::Group
                    },
                    defaults: {},
                    effects: {
                        search => {
                            entity: search_index::Entity,
                            mapping: SearchMap,
                            owner: |row: &RowView<genres::Entity>| -> Result<Vec<Value>, DbErr> {
                                Ok(vec![Some(row.read::<i32>(genres::Column::Id)?.to_string()).into(), Some("genre".to_owned()).into()])
                            },
                            derive: |_: &RowView<genres::Entity>, value: Option<&Genre>| search_documents(value.map(|value| value.name.as_str())),
                        }
                    },
                    limits: {
                        name => (0, 16384),
                        group => (0, 16384)
                    },
                    identity: |value: &Genre| -> Result<Uuid, DbErr> {
                        Ok(catalog_identity::parent(ParentKind::Genre, &value.name))
                    },
                }
            },
            Playlists => {
                tag: "playlists",
                entity: playlists::Entity,
                value: Playlist,
                mapping: PlaylistMap,
                policy: {
                    uuid: playlists::Column::SourceUuid,
                    fields: {
                        name: String => playlists::Column::Name,
                        group: String => playlists::Column::Group
                    },
                    defaults: {},
                    effects: {
                        search => {
                            entity: search_index::Entity,
                            mapping: SearchMap,
                            owner: |row: &RowView<playlists::Entity>| -> Result<Vec<Value>, DbErr> {
                                Ok(vec![Some(row.read::<i32>(playlists::Column::Id)?.to_string()).into(), Some("playlist".to_owned()).into()])
                            },
                            derive: |_: &RowView<playlists::Entity>, value: Option<&Playlist>| search_documents(value.map(|value| value.name.as_str())),
                        }
                    },
                    limits: {
                        name => (0, 16384),
                        group => (0, 16384)
                    },
                }
            },
            Tracks => {
                tag: "tracks",
                entity: media_files::Entity,
                value: Track,
                mapping: TrackMap,
                policy: {
                    uuid: media_files::Column::SourceUuid,
                    fields: {
                        extension: String => media_files::Column::Extension,
                        content_hash: Option<String> => media_files::Column::ContentHash,
                        content_size: Option<i64> => media_files::Column::ContentSize,
                        duration: DurationValue => media_files::Column::Duration,
                        sample_rate: i32 => media_files::Column::SampleRate,
                        cover_art_id: Option<Uuid> => media_files::Column::CoverArtUuid
                    },
                    defaults: {
                        media_files::Column::FileName => "",
                        media_files::Column::Directory => "",
                        media_files::Column::FileHash => "",
                        media_files::Column::LastModified => "",
                        media_files::Column::LocalAvailable => false,
                        media_files::Column::CoverArtCheckedAt => None::<String>,
                    },
                    local_reads: [media_files::Column::LocalAvailable, media_files::Column::FileName, media_files::Column::ChangeToken],
                    lists: {
                        metadata: MetadataTag => {
                            entity: source_tags::Entity,
                            mapping: MetadataMap,
                            owner: |row: &RowView<media_files::Entity>| -> Result<Vec<Value>, DbErr> {
                                Ok(vec![row.read::<i32>(media_files::Column::Id)?.into()])
                            }
                        }
                    },
                    effects: {
                        search => {
                            entity: search_index::Entity,
                            mapping: SearchMap,
                            owner: |row: &RowView<media_files::Entity>| -> Result<Vec<Value>, DbErr> {
                                Ok(vec![Some(row.read::<i32>(media_files::Column::Id)?.to_string()).into(), Some("track".to_owned()).into()])
                            },
                            derive: |row: &RowView<media_files::Entity>, value: Option<&Track>| {
                                let Some(value) = value else { return search_documents_many(Vec::new()); };
                                let filename = row.read::<String>(media_files::Column::FileName)?;
                                search_documents_many(track_search_texts(&value.metadata, &filename))
                            },
                        }
                    },
                    local_updates: |before: Option<&RowView<media_files::Entity>>,
                    value: &Track| -> Result<Vec<(media_files::Column, Value)>, DbErr> {
                        // Emit a true diff: an unchanged availability must not force a
                        // rewrite, so derived-only projection can skip the source row.
                        let Some(before) = before else { return Ok(Vec::new()); };
                        let current = before.read::<bool>(media_files::Column::LocalAvailable)?;
                        let available = current && (value.content_hash.is_none() || (before.read::<Option<String>>(media_files::Column::ContentHash)? == value.content_hash && before.read::<Option<i64>>(media_files::Column::ContentSize)? == value.content_size));
                        if available == current { return Ok(Vec::new()); }
                        Ok(vec![(media_files::Column::LocalAvailable, available.into())])
                    },
                    after_project: { run: project_track_row_evidence, reads: synced::READ_LIMIT, mutations: synced::MUTATION_LIMIT },
                    references: {
                        cover_art_id => "artworks"
                    },
                    limits: {
                        extension => (0, 32),
                        content_hash => (64, 64),
                        content_size => (0, i64::MAX as i128),
                        sample_rate => (0, i32::MAX as i128)
                    },
                    validate: |_: Uuid,
                    value: Option<&Track>| -> Result<(), DbErr> {
                        if let Some(value) = value {
                            validate_blob(value.content_hash.as_deref(), value.content_size)?;
                        } Ok(())
                    },
                }
            },
            Artworks => {
                tag: "artworks",
                entity: media_cover_art::Entity,
                value: Artwork,
                mapping: ArtworkMap,
                policy: {
                    uuid: media_cover_art::Column::SourceUuid,
                    fields: {
                        digest: String => media_cover_art::Column::ContentHash,
                        size: i64 => media_cover_art::Column::ContentSize,
                        primary_color: Option<i32> => media_cover_art::Column::PrimaryColor
                    },
                    defaults: {
                        media_cover_art::Column::FileHash => "",
                        media_cover_art::Column::Binary => Vec::<u8>::new(),
                        media_cover_art::Column::LocalAvailable => false
                    },
                    // The library migration leaves a cover over the size limit without a digest and
                    // marks it unavailable, so it has nothing to sync.
                    source_filter: Condition::all().add(media_cover_art::Column::SourceUuid.ne(Uuid::nil().to_string())).add(media_cover_art::Column::SourceUuid.ne("")).add(media_cover_art::Column::ContentHash.is_not_null()),
                    limits: {
                        digest => (64, 64),
                        size => (1, 8 * 1024 * 1024)
                    },
                    identity: |value: &Artwork| -> Result<Uuid, DbErr> {
                        Ok(catalog_identity::artwork(&value.digest))
                    },
                    validate: |_: Uuid,
                    value: Option<&Artwork>| -> Result<(), DbErr> {
                        if let Some(value) = value {
                            validate_blob(Some(&value.digest), Some(value.size))?;
                        } Ok(())
                    },
                }
            },
            FileArtists => {
                tag: "file_artists",
                entity: audio_artists::Entity,
                value: FileArtist,
                mapping: FileArtistMap,
                policy: {
                    uuid: audio_artists::Column::SourceUuid,
                    fields: {
                        file_id: Uuid => audio_artists::Column::TrackUuid,
                        artist_id: Uuid => audio_artists::Column::ArtistUuid
                    },
                    defaults: {},
                    references: {
                        file_id => "tracks",
                        artist_id => "artists"
                    },
                    identity: |value: &FileArtist| -> Result<Uuid, DbErr> {
                        Ok(catalog_identity::membership(value.file_id, ParentKind::Artist, value.artist_id))
                    },
                }
            },
            FileGenres => {
                tag: "file_genres",
                entity: media_file_genres::Entity,
                value: FileGenre,
                mapping: FileGenreMap,
                policy: {
                    uuid: media_file_genres::Column::SourceUuid,
                    fields: {
                        file_id: Uuid => media_file_genres::Column::TrackUuid,
                        genre_id: Uuid => media_file_genres::Column::GenreUuid
                    },
                    defaults: {},
                    references: {
                        file_id => "tracks",
                        genre_id => "genres"
                    },
                    identity: |value: &FileGenre| -> Result<Uuid, DbErr> {
                        Ok(catalog_identity::membership(value.file_id, ParentKind::Genre, value.genre_id))
                    },
                }
            },
            TrackAlbums => {
                tag: "track_albums",
                entity: track_album_sources::Entity,
                value: TrackAlbum,
                mapping: TrackAlbumMap,
                policy: {
                    uuid: track_album_sources::Column::SourceUuid,
                    fields: {
                        track_id: Uuid => track_album_sources::Column::TrackUuid,
                        album_id: Uuid => track_album_sources::Column::AlbumUuid,
                        track_number: Option<i32> => track_album_sources::Column::TrackNumber
                    },
                    defaults: {},
                    after_project: { run: project_track_evidence, reads: synced::READ_LIMIT, mutations: synced::MUTATION_LIMIT },
                    references: {
                        track_id => "tracks",
                        album_id => "albums"
                    },
                    limits: {
                        track_number => (0, i32::MAX as i128)
                    },
                    identity: |value: &TrackAlbum| -> Result<Uuid, DbErr> {
                        Ok(value.track_id)
                    },
                }
            },
            Likes => {
                tag: "likes",
                entity: media_file_likes::Entity,
                value: Liked,
                mapping: LikedMap,
                policy: {
                    uuid: media_file_likes::Column::SourceUuid,
                    fields: {
                        track_id: Uuid => media_file_likes::Column::TrackUuid,
                        liked: bool => media_file_likes::Column::Liked,
                        updated_at: String => media_file_likes::Column::UpdatedAt
                    },
                    defaults: {},
                    references: {
                        track_id => "tracks"
                    },
                    limits: {
                        updated_at => (0, 64)
                    },
                    identity: |value: &Liked| -> Result<Uuid, DbErr> {
                        Ok(value.track_id)
                    },
                }
            },
            PlaylistEntries => {
                tag: "playlist_entries",
                entity: media_file_playlists::Entity,
                value: PlaylistEntry,
                mapping: PlaylistEntryMap,
                policy: {
                    uuid: media_file_playlists::Column::SourceUuid,
                    fields: {
                        playlist_id: Uuid => media_file_playlists::Column::PlaylistUuid,
                        track_id: Uuid => media_file_playlists::Column::TrackUuid,
                        position: i32 => media_file_playlists::Column::Position
                    },
                    defaults: {},
                    references: {
                        playlist_id => "playlists",
                        track_id => "tracks"
                    },
                }
            },
            PlaybackStatistics => {
                tag: "playback_statistics",
                entity: media_file_stats::Entity,
                value: PlaybackStatistics,
                mapping: PlaybackStatisticsMap,
                policy: {
                    uuid: media_file_stats::Column::SourceUuid,
                    fields: {
                        track_id: Uuid => media_file_stats::Column::TrackUuid,
                        device_id: Uuid => media_file_stats::Column::DeviceId,
                        skipped: i32 => media_file_stats::Column::Skipped,
                        played_through: i32 => media_file_stats::Column::PlayedThrough,
                        updated_at: String => media_file_stats::Column::UpdatedAt
                    },
                    defaults: {},
                    references: {
                        track_id => "tracks"
                    },
                    limits: {
                        skipped => (0, i32::MAX as i128),
                        played_through => (0, i32::MAX as i128),
                        updated_at => (0, 64)
                    },
                    owner: {
                        field: device_id,
                        allow_removal: false
                    },
                    identity: |value: &PlaybackStatistics| -> Result<Uuid, DbErr> {
                        Ok(Uuid::new_v5(&value.track_id, value.device_id.as_bytes()))
                    },
                }
            },
            PlaybackHistoryEvents => {
                tag: "playback_history_events",
                entity: playback_history_events::Entity,
                value: PlaybackHistoryEvent,
                mapping: PlaybackHistoryEventMap,
                policy: {
                    uuid: playback_history_events::Column::EventUuid,
                    fields: {
                        media_source_kind: String => playback_history_events::Column::MediaSourceKind,
                        track_key: String => playback_history_events::Column::TrackKey,
                        content_hash: Option<String> => playback_history_events::Column::ContentHash,
                        device_id: String => playback_history_events::Column::DeviceId,
                        started_at: String => playback_history_events::Column::StartedAt,
                        ended_at: String => playback_history_events::Column::EndedAt,
                        local_tz_offset_min: i32 => playback_history_events::Column::LocalTzOffsetMin,
                        local_date: String => playback_history_events::Column::LocalDate,
                        local_hour: i32 => playback_history_events::Column::LocalHour,
                        listened_ms: i64 => playback_history_events::Column::ListenedMs,
                        track_duration_ms: i64 => playback_history_events::Column::TrackDurationMs,
                        outcome: String => playback_history_events::Column::Outcome,
                        source_context: String => playback_history_events::Column::SourceContext,
                        source_entity_uuid: Option<String> => playback_history_events::Column::SourceEntityUuid,
                        session_id: String => playback_history_events::Column::SessionId,
                        snap_title: String => playback_history_events::Column::SnapTitle,
                        snap_artist: String => playback_history_events::Column::SnapArtist,
                        snap_album: String => playback_history_events::Column::SnapAlbum,
                        ext_json: Option<String> => playback_history_events::Column::ExtJson
                    },
                    defaults: {},
                    after_project: { run: mark_history_dirty_date, reads: 1, mutations: 3 },
                    limits: {
                        media_source_kind => (1, 32),
                        track_key => (1, 256),
                        content_hash => (0, 128),
                        device_id => (1, 128),
                        started_at => (1, 64),
                        ended_at => (1, 64),
                        local_tz_offset_min => (-720, 840),
                        local_date => (10, 10),
                        local_hour => (0, 23),
                        listened_ms => (0, i64::MAX as i128),
                        track_duration_ms => (0, i64::MAX as i128),
                        outcome => (1, 32),
                        source_context => (1, 32),
                        source_entity_uuid => (0, 128),
                        session_id => (1, 128),
                        snap_title => (0, 256),
                        snap_artist => (0, 256),
                        snap_album => (0, 256),
                        ext_json => (0, 2048)
                    },
                    validate: validate_playback_history_event,
                }
            },
            Mixes => {
                tag: "mixes",
                entity: mixes::Entity,
                value: Mix,
                mapping: MixMap,
                policy: {
                    uuid: mixes::Column::SourceUuid,
                    fields: {
                        name: String => mixes::Column::Name,
                        group: String => mixes::Column::Group,
                        mode: Option<i32> => mixes::Column::Mode,
                        scriptlet_mode: bool => mixes::Column::ScriptletMode,
                        locked: bool => mixes::Column::Locked
                    },
                    defaults: {},
                    lists: {
                        queries: MixClause => {
                            entity: mix_queries::Entity,
                            mapping: MixClauseMap,
                            owner: |row: &RowView<mixes::Entity>| -> Result<Vec<Value>, DbErr> {
                                Ok(vec![row.read::<String>(mixes::Column::SourceUuid)?.into()])
                            }
                        }
                    },
                    effects: {
                        search => {
                            entity: search_index::Entity,
                            mapping: SearchMap,
                            owner: |row: &RowView<mixes::Entity>| -> Result<Vec<Value>, DbErr> {
                                Ok(vec![Some(row.read::<i32>(mixes::Column::Id)?.to_string()).into(), Some("mix".to_owned()).into()])
                            },
                            derive: |_: &RowView<mixes::Entity>, value: Option<&Mix>| search_documents(value.map(|value| value.name.as_str())),
                        }
                    },
                    limits: {
                        name => (0, 16384),
                        group => (0, 16384)
                    },
                }
            },
            Fingerprints => {
                tag: "fingerprints",
                entity: media_file_fingerprint::Entity,
                value: Fingerprint,
                mapping: FingerprintMap,
                policy: {
                    uuid: media_file_fingerprint::Column::SourceUuid,
                    fields: {
                        file_id: Uuid => media_file_fingerprint::Column::TrackUuid,
                        bytes: BinaryValue => media_file_fingerprint::Column::Fingerprint,
                        is_duplicated: i32 => media_file_fingerprint::Column::IsDuplicated,
                        source_hash: Option<String> => media_file_fingerprint::Column::SourceHash,
                        source_size: Option<i64> => media_file_fingerprint::Column::SourceSize,
                        algorithm: Option<String> => media_file_fingerprint::Column::Algorithm,
                        configuration: Option<String> => media_file_fingerprint::Column::Configuration,
                        format_version: Option<i32> => media_file_fingerprint::Column::FormatVersion
                    },
                    defaults: {},
                    source_filter: Condition::all().add(Expr::cust_with_values("length(fingerprint) <= ?", [MAX_PORTABLE_FINGERPRINT_BYTES as i64])),
                    references: {
                        file_id => "tracks"
                    },
                    limits: {
                        bytes => (0, MAX_PORTABLE_FINGERPRINT_BYTES as i128),
                        source_hash => (64, 64),
                        source_size => (0, i64::MAX as i128),
                        algorithm => (1, 256),
                        configuration => (1, 256),
                        format_version => (0, i32::MAX as i128)
                    },
                    identity: |value: &Fingerprint| -> Result<Uuid, DbErr> {
                        Ok(catalog_identity::fingerprint(value.file_id, value.algorithm.as_deref(), value.configuration.as_deref(), value.format_version))
                    },
                    validate: |_: Uuid,
                    value: Option<&Fingerprint>| -> Result<(), DbErr> {
                        if let Some(value) = value {
                            validate_blob(value.source_hash.as_deref(), value.source_size)?;
                            validate_provenance(value.algorithm.as_deref(), value.configuration.as_deref(), value.format_version)?;
                        } Ok(())
                    },
                }
            },
            Similarities => {
                tag: "similarities",
                entity: media_file_similarity::Entity,
                value: Similarity,
                mapping: SimilarityMap,
                policy: {
                    uuid: media_file_similarity::Column::SourceUuid,
                    fields: {
                        first_file_id: Uuid => media_file_similarity::Column::FirstTrackUuid,
                        second_file_id: Uuid => media_file_similarity::Column::SecondTrackUuid,
                        first_source_hash: Option<String> => media_file_similarity::Column::FirstSourceHash,
                        first_source_size: Option<i64> => media_file_similarity::Column::FirstSourceSize,
                        second_source_hash: Option<String> => media_file_similarity::Column::SecondSourceHash,
                        second_source_size: Option<i64> => media_file_similarity::Column::SecondSourceSize,
                        algorithm: Option<String> => media_file_similarity::Column::Algorithm,
                        configuration: Option<String> => media_file_similarity::Column::Configuration,
                        format_version: Option<i32> => media_file_similarity::Column::FormatVersion,
                        score: ScoreValue => media_file_similarity::Column::Similarity
                    },
                    defaults: {},
                    references: {
                        first_file_id => "tracks",
                        second_file_id => "tracks"
                    },
                    limits: {
                        first_source_hash => (64, 64),
                        first_source_size => (0, i64::MAX as i128),
                        second_source_hash => (64, 64),
                        second_source_size => (0, i64::MAX as i128),
                        algorithm => (1, 256),
                        configuration => (1, 256),
                        format_version => (0, i32::MAX as i128)
                    },
                    identity: |value: &Similarity| -> Result<Uuid, DbErr> {
                        Ok(catalog_identity::similarity(value.first_file_id, value.second_file_id, value.algorithm.as_deref(), value.configuration.as_deref(), value.format_version))
                    },
                    validate: |_: Uuid,
                    value: Option<&Similarity>| -> Result<(), DbErr> {
                        if let Some(value) = value {
                            validate_blob(value.first_source_hash.as_deref(), value.first_source_size)?;
                            validate_blob(value.second_source_hash.as_deref(), value.second_source_size)?;
                            validate_provenance(value.algorithm.as_deref(), value.configuration.as_deref(), value.format_version)?;
                        } Ok(())
                    },
                }
            },

        }
    }
}

pub async fn encode_source_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    key: &ObjectKey,
) -> anyhow::Result<Option<Payload>> {
    Ok(RuneModel::encode_on(db, key).await?)
}

pub async fn author_source_on(
    tx: &sea_orm::DatabaseTransaction,
    store: &crate::sync::SeaOrmSyncStore,
    key: ObjectKey,
) -> anyhow::Result<()> {
    let encoded = RuneModel::encode_row_on(tx, &key)
        .await?
        .ok_or_else(|| anyhow::anyhow!("source row missing during authoring"))?;
    let value = encoded.payload();
    if store
        .get_on(tx, &key)
        .await?
        .is_none_or(|record| record.value.as_ref() != Some(value))
    {
        store
            .author_on(tx, key.clone(), Some(value.clone()))
            .await?;
        RuneModel::project_derived_on(tx, &encoded).await?;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub enum PendingAuthor {
    Source(ObjectKey),
    Remove(ObjectKey),
}

impl PendingAuthor {
    fn key(&self) -> &ObjectKey {
        match self {
            Self::Source(key) | Self::Remove(key) => key,
        }
    }
}

fn collection_batch_rank(collection: &Collection) -> u8 {
    match collection {
        Collection::Artists => 0,
        Collection::Albums => 1,
        Collection::Genres => 2,
        Collection::Artworks => 3,
        Collection::Tracks => 4,
        Collection::FileArtists => 5,
        Collection::FileGenres => 6,
        Collection::TrackAlbums => 7,
        _ => 8,
    }
}

pub async fn author_sources_on(
    tx: &sea_orm::DatabaseTransaction,
    store: &crate::sync::SeaOrmSyncStore,
    pending: &[PendingAuthor],
) -> anyhow::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    use std::collections::BTreeMap;
    // Keep only the final operation for each key, then group by collection
    // (parents before children) so dot counters within each collection are
    // contiguous and sync_observed coalesces into a single interval per batch.
    let mut last_index = BTreeMap::new();
    for (idx, item) in pending.iter().enumerate() {
        last_index.insert(item.key(), idx);
    }
    let mut ordered: Vec<&PendingAuthor> = pending
        .iter()
        .enumerate()
        .filter(|(idx, item)| last_index.get(item.key()).copied() == Some(*idx))
        .map(|(_, item)| item)
        .collect();
    ordered.sort_by_key(|item| collection_batch_rank(&item.key().collection));

    let source_keys: Vec<ObjectKey> = ordered
        .iter()
        .filter_map(|item| match item {
            PendingAuthor::Source(key) => Some(key.clone()),
            PendingAuthor::Remove(_) => None,
        })
        .collect();
    let mut encoded_by_key = RuneModel::encode_rows_on(tx, &source_keys).await?;
    let mut batch = Vec::with_capacity(ordered.len());
    let mut encoded_rows = Vec::with_capacity(ordered.len());
    for item in ordered {
        match item {
            PendingAuthor::Source(key) => {
                let encoded = encoded_by_key
                    .remove(key)
                    .ok_or_else(|| anyhow::anyhow!("source row missing during authoring"))?;
                let value = encoded.payload().clone();
                batch.push((key.clone(), Some(value)));
                encoded_rows.push(Some(encoded));
            }
            PendingAuthor::Remove(key) => {
                batch.push((key.clone(), None));
                encoded_rows.push(None);
            }
        }
    }
    let authored = store.author_batch_if_changed_on(tx, batch).await?;
    let changed: Vec<&sync_orm::registry::EncodedSource<RuneModel>> = authored
        .iter()
        .zip(&encoded_rows)
        .filter_map(|(result, encoded)| result.is_some().then_some(encoded.as_ref()).flatten())
        .collect();
    RuneModel::project_derived_batch_on(tx, &changed).await?;
    Ok(())
}
pub fn blob_reference(hash: Option<&str>, size: Option<i64>) -> Result<Option<BlobRef>, DbErr> {
    validate_blob(hash, size)?;
    Ok(hash.zip(size).map(|(hash, size)| BlobRef {
        digest: hash.to_owned(),
        size: size as u64,
    }))
}
impl Track {
    pub fn blob(&self) -> Result<Option<BlobRef>, DbErr> {
        blob_reference(self.content_hash.as_deref(), self.content_size)
    }
    pub fn title(&self) -> &str {
        self.metadata
            .iter()
            .find(|tag| tag.key == "track_title")
            .map_or("", |tag| tag.value.as_str())
    }
}
impl Artwork {
    pub fn body(&self) -> Result<BlobRef, DbErr> {
        blob_reference(Some(&self.digest), Some(self.size))?
            .ok_or_else(|| DbErr::Custom("missing artwork content identity".into()))
    }
}
pub type ObjectKey = sync::ObjectKey<RuneModel>;
pub type Record = sync::Record<RuneModel>;
pub type Scope = sync::Scope<RuneModel>;
pub type PageRequest = sync::PageRequest<RuneModel>;
pub type ChangePage = sync::ChangePage<RuneModel>;
pub type MemorySyncStore = sync::MemorySyncStore<RuneModel>;
pub type StorePeer = sync::StorePeer<RuneModel>;
pub trait RuneObjectKey {
    fn liked(track_id: Uuid) -> Self;
    fn track_album(track_id: Uuid) -> Self;
}
impl RuneObjectKey for ObjectKey {
    fn liked(track_id: Uuid) -> Self {
        Self {
            collection: Collection::Likes,
            id: track_id,
        }
    }
    fn track_album(track_id: Uuid) -> Self {
        Self {
            collection: Collection::TrackAlbums,
            id: track_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::music_metadata::browse_handles;
    use crate::test_fixtures::fixtures;
    use sea_orm::{DatabaseConnection, QueryFilter, QueryOrder, Set, TransactionTrait};
    use std::sync::{Arc, Mutex};

    /// Seed one local track with tags plus an artist, album, and genre.
    /// Returns the keys in the order both projections should visit them.
    async fn seed(db: &DatabaseConnection) -> anyhow::Result<Vec<ObjectKey>> {
        let track_id = Uuid::from_u128(1);
        let artist_id = catalog_identity::parent(ParentKind::Artist, "Aurora");
        let album_id = catalog_identity::parent(ParentKind::Album, "Nightfall");
        let genre_id = catalog_identity::parent(ParentKind::Genre, "Ambient");
        media_files::Entity::insert(media_files::ActiveModel {
            source_uuid: Set(track_id.to_string()),
            file_name: Set("song.flac".into()),
            directory: Set(String::new()),
            extension: Set("flac".into()),
            file_hash: Set("file-hash".into()),
            last_modified: Set("2026-01-01".into()),
            sample_rate: Set(44100),
            duration: Set(Decimal::ONE),
            local_available: Set(true),
            content_hash: Set(Some("a".repeat(64))),
            content_size: Set(Some(1024)),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
        let file = media_files::Entity::find()
            .filter(media_files::Column::SourceUuid.eq(track_id.to_string()))
            .one(db)
            .await?
            .expect("seeded track");
        for (position, key, value) in [(0, "track_title", "Nébula"), (1, "artist", "Aurora")] {
            source_tags::Entity::insert(source_tags::ActiveModel {
                file_id: Set(file.id),
                position: Set(position),
                meta_key: Set(key.into()),
                meta_value: Set(value.into()),
                source_uuid: Set(Uuid::from_u128(10 + position as u128).to_string()),
                ..Default::default()
            })
            .exec_without_returning(db)
            .await?;
        }
        portable_artists::Entity::insert(portable_artists::ActiveModel {
            source_uuid: Set(artist_id.to_string()),
            name: Set("Aurora".into()),
            group: Set("M".into()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
        portable_albums::Entity::insert(portable_albums::ActiveModel {
            source_uuid: Set(album_id.to_string()),
            name: Set("Nightfall".into()),
            group: Set("M".into()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
        genres::Entity::insert(genres::ActiveModel {
            source_uuid: Set(genre_id.to_string()),
            name: Set("Ambient".into()),
            group: Set("M".into()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
        Ok(vec![
            ObjectKey {
                collection: Collection::Artists,
                id: artist_id,
            },
            ObjectKey {
                collection: Collection::Albums,
                id: album_id,
            },
            ObjectKey {
                collection: Collection::Genres,
                id: genre_id,
            },
            ObjectKey {
                collection: Collection::Tracks,
                id: track_id,
            },
        ])
    }

    async fn ordered<E: EntityTrait>(
        db: &DatabaseConnection,
        column: E::Column,
    ) -> Result<Vec<E::Model>, DbErr> {
        E::find().order_by_asc(column).all(db).await
    }

    async fn search_rows(db: &DatabaseConnection) -> Result<Vec<search_index::Model>, DbErr> {
        search_index::Entity::find()
            .order_by_asc(search_index::Column::Key)
            .order_by_asc(search_index::Column::Doc)
            .all(db)
            .await
    }

    #[tokio::test]
    async fn derived_projection_matches_full_projection_without_rewriting_sources()
    -> anyhow::Result<()> {
        let full = fixtures::memory_database(Uuid::new_v4()).await?;
        let mut derived = fixtures::memory_database(Uuid::new_v4()).await?;
        let keys = seed(&full).await?;
        seed(&derived).await?;

        let statements = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&statements);
        derived.set_metric_callback(move |info| {
            captured.lock().unwrap().push(info.statement.sql.clone());
        });

        let full_tx = full.begin().await?;
        for key in &keys {
            let value = RuneModel::encode_on(&full_tx, key)
                .await?
                .expect("seeded source row");
            RuneModel::project_on(&full_tx, key, Some(&value)).await?;
        }
        full_tx.commit().await?;

        let derived_tx = derived.begin().await?;
        for key in &keys {
            let encoded = RuneModel::encode_row_on(&derived_tx, key)
                .await?
                .expect("seeded source row");
            RuneModel::project_derived_on(&derived_tx, &encoded).await?;
        }
        derived_tx.commit().await?;

        for sql in statements.lock().unwrap().iter() {
            assert!(
                !sql.contains("UPDATE \"media_files\""),
                "derived projection rewrote the source row: {sql}"
            );
            assert!(
                !sql.contains("DELETE FROM \"music_metadata_source_tags\""),
                "derived projection reconciled owned tags: {sql}"
            );
        }

        assert_eq!(
            ordered::<media_files::Entity>(&full, media_files::Column::Id).await?,
            ordered::<media_files::Entity>(&derived, media_files::Column::Id).await?
        );
        assert_eq!(
            ordered::<source_tags::Entity>(&full, source_tags::Column::Id).await?,
            ordered::<source_tags::Entity>(&derived, source_tags::Column::Id).await?
        );
        assert_eq!(
            ordered::<portable_artists::Entity>(&full, portable_artists::Column::Id).await?,
            ordered::<portable_artists::Entity>(&derived, portable_artists::Column::Id).await?
        );
        assert_eq!(
            ordered::<portable_albums::Entity>(&full, portable_albums::Column::Id).await?,
            ordered::<portable_albums::Entity>(&derived, portable_albums::Column::Id).await?
        );
        assert_eq!(
            ordered::<genres::Entity>(&full, genres::Column::Id).await?,
            ordered::<genres::Entity>(&derived, genres::Column::Id).await?
        );
        let full_search = search_rows(&full).await?;
        assert_eq!(full_search, search_rows(&derived).await?);
        assert_eq!(full_search.len(), 10);
        assert_eq!(
            ordered::<browse_handles::Entity>(&full, browse_handles::Column::Id).await?,
            ordered::<browse_handles::Entity>(&derived, browse_handles::Column::Id).await?
        );
        assert_eq!(browse_handles::Entity::find().all(&derived).await?.len(), 2);
        Ok(())
    }

    /// Seed four local tracks with tags plus two artists, albums, and genres.
    /// Keys are contiguous per collection, matching the batch visit order.
    async fn seed_batch(db: &DatabaseConnection) -> anyhow::Result<Vec<ObjectKey>> {
        let mut keys = Vec::new();
        for name in ["Aurora", "Borealis"] {
            let id = catalog_identity::parent(ParentKind::Artist, name);
            portable_artists::Entity::insert(portable_artists::ActiveModel {
                source_uuid: Set(id.to_string()),
                name: Set(name.into()),
                group: Set("M".into()),
                ..Default::default()
            })
            .exec_without_returning(db)
            .await?;
            keys.push(ObjectKey {
                collection: Collection::Artists,
                id,
            });
        }
        for name in ["Nightfall", "Daybreak"] {
            let id = catalog_identity::parent(ParentKind::Album, name);
            portable_albums::Entity::insert(portable_albums::ActiveModel {
                source_uuid: Set(id.to_string()),
                name: Set(name.into()),
                group: Set("M".into()),
                ..Default::default()
            })
            .exec_without_returning(db)
            .await?;
            keys.push(ObjectKey {
                collection: Collection::Albums,
                id,
            });
        }
        for name in ["Ambient", "Downtempo"] {
            let id = catalog_identity::parent(ParentKind::Genre, name);
            genres::Entity::insert(genres::ActiveModel {
                source_uuid: Set(id.to_string()),
                name: Set(name.into()),
                group: Set("M".into()),
                ..Default::default()
            })
            .exec_without_returning(db)
            .await?;
            keys.push(ObjectKey {
                collection: Collection::Genres,
                id,
            });
        }
        for index in 0..4_u128 {
            let track_id = Uuid::from_u128(index + 1);
            media_files::Entity::insert(media_files::ActiveModel {
                source_uuid: Set(track_id.to_string()),
                file_name: Set(format!("song{index}.flac")),
                directory: Set(String::new()),
                extension: Set("flac".into()),
                file_hash: Set(format!("file-hash-{index}")),
                last_modified: Set("2026-01-01".into()),
                sample_rate: Set(44100),
                duration: Set(Decimal::ONE),
                local_available: Set(true),
                content_hash: Set(Some(char::from(b'a' + index as u8).to_string().repeat(64))),
                content_size: Set(Some(1024 + index as i64)),
                ..Default::default()
            })
            .exec_without_returning(db)
            .await?;
            let file = media_files::Entity::find()
                .filter(media_files::Column::SourceUuid.eq(track_id.to_string()))
                .one(db)
                .await?
                .expect("seeded track");
            for (position, key, value) in [
                (0, "track_title", format!("Nébula {index}")),
                (1, "artist", "Aurora".to_owned()),
            ] {
                source_tags::Entity::insert(source_tags::ActiveModel {
                    file_id: Set(file.id),
                    position: Set(position),
                    meta_key: Set(key.into()),
                    meta_value: Set(value),
                    source_uuid: Set(
                        Uuid::from_u128(100 + index * 10 + position as u128).to_string()
                    ),
                    ..Default::default()
                })
                .exec_without_returning(db)
                .await?;
            }
            keys.push(ObjectKey {
                collection: Collection::Tracks,
                id: track_id,
            });
        }
        Ok(keys)
    }

    #[tokio::test]
    async fn batch_encode_and_derived_projection_match_per_item_projection() -> anyhow::Result<()> {
        let mut full = fixtures::memory_database(Uuid::new_v4()).await?;
        let mut batched = fixtures::memory_database(Uuid::new_v4()).await?;
        let keys = seed_batch(&full).await?;
        seed_batch(&batched).await?;

        let full_inserts = Arc::new(Mutex::new(0_usize));
        let captured = Arc::clone(&full_inserts);
        full.set_metric_callback(move |info| {
            if info.statement.sql.contains("INSERT INTO \"search_index\"") {
                *captured.lock().unwrap() += 1;
            }
        });
        let batch_inserts = Arc::new(Mutex::new(0_usize));
        let captured = Arc::clone(&batch_inserts);
        batched.set_metric_callback(move |info| {
            if info.statement.sql.contains("INSERT INTO \"search_index\"") {
                *captured.lock().unwrap() += 1;
            }
        });

        let full_tx = full.begin().await?;
        for key in &keys {
            let value = RuneModel::encode_on(&full_tx, key)
                .await?
                .expect("seeded source row");
            RuneModel::project_on(&full_tx, key, Some(&value)).await?;
        }
        full_tx.commit().await?;

        let batch_tx = batched.begin().await?;
        let encoded = RuneModel::encode_rows_on(&batch_tx, &keys).await?;
        assert_eq!(encoded.len(), keys.len());
        let encoded_in_order: Vec<_> = keys.iter().map(|key| &encoded[key]).collect();
        RuneModel::project_derived_batch_on(&batch_tx, &encoded_in_order).await?;
        batch_tx.commit().await?;

        assert_eq!(
            ordered::<media_files::Entity>(&full, media_files::Column::Id).await?,
            ordered::<media_files::Entity>(&batched, media_files::Column::Id).await?
        );
        assert_eq!(
            ordered::<source_tags::Entity>(&full, source_tags::Column::Id).await?,
            ordered::<source_tags::Entity>(&batched, source_tags::Column::Id).await?
        );
        assert_eq!(
            ordered::<portable_artists::Entity>(&full, portable_artists::Column::Id).await?,
            ordered::<portable_artists::Entity>(&batched, portable_artists::Column::Id).await?
        );
        assert_eq!(
            ordered::<portable_albums::Entity>(&full, portable_albums::Column::Id).await?,
            ordered::<portable_albums::Entity>(&batched, portable_albums::Column::Id).await?
        );
        assert_eq!(
            ordered::<genres::Entity>(&full, genres::Column::Id).await?,
            ordered::<genres::Entity>(&batched, genres::Column::Id).await?
        );
        let full_search = search_rows(&full).await?;
        assert_eq!(full_search, search_rows(&batched).await?);
        assert_eq!(full_search.len(), 28);
        assert_eq!(
            ordered::<browse_handles::Entity>(&full, browse_handles::Column::Id).await?,
            ordered::<browse_handles::Entity>(&batched, browse_handles::Column::Id).await?
        );
        assert_eq!(browse_handles::Entity::find().all(&batched).await?.len(), 4);

        // Per-item projection inserts once per source row; the batch path
        // inserts once per collection (artists, albums, genres, tracks).
        assert_eq!(*full_inserts.lock().unwrap(), 10);
        assert_eq!(*batch_inserts.lock().unwrap(), 4);
        Ok(())
    }

    fn sample_history_event(local_date: &str) -> PlaybackHistoryEvent {
        PlaybackHistoryEvent {
            media_source_kind: "local_file".into(),
            track_key: Uuid::from_u128(42).to_string(),
            content_hash: Some("a".repeat(64)),
            device_id: Uuid::from_u128(7).to_string(),
            started_at: format!("{local_date}T10:00:00Z"),
            ended_at: format!("{local_date}T10:03:00Z"),
            local_tz_offset_min: -300,
            local_date: local_date.into(),
            local_hour: 5,
            listened_ms: 180_000,
            track_duration_ms: 180_000,
            outcome: "completed".into(),
            source_context: "album".into(),
            source_entity_uuid: Some(Uuid::from_u128(99).to_string()),
            session_id: Uuid::from_u128(100).to_string(),
            snap_title: "Track Title".into(),
            snap_artist: "Artist Name".into(),
            snap_album: "Album Name".into(),
            ext_json: Some(r#"{"a":{"b":{"c":{"d":1}}}}"#.into()),
        }
    }

    #[test]
    fn playback_history_event_validation_enforces_spec_bounds() {
        let id = Uuid::new_v4();
        let valid = sample_history_event("2026-12-15");
        assert!(validate_playback_history_event(id, Some(&valid)).is_ok());

        for bad_slug in ["Bad-Outcome", "UPPER", "café", "", &"a".repeat(33)] {
            let mut candidate = valid.clone();
            candidate.outcome = bad_slug.into();
            assert!(
                validate_playback_history_event(id, Some(&candidate)).is_err(),
                "expected bad slug to fail: {bad_slug}"
            );
        }

        for bad_date in [
            "2025-02-29",
            "2026-04-31",
            "2026-00-10",
            "2026-13-01",
            "2026-02-30",
        ] {
            let mut candidate = valid.clone();
            candidate.local_date = bad_date.into();
            assert!(
                validate_playback_history_event(id, Some(&candidate)).is_err(),
                "expected invalid date to fail: {bad_date}"
            );
        }

        for bad_hour in [-1, 24] {
            let mut candidate = valid.clone();
            candidate.local_hour = bad_hour;
            assert!(validate_playback_history_event(id, Some(&candidate)).is_err());
        }

        let mut negative_listened = valid.clone();
        negative_listened.listened_ms = -1;
        assert!(validate_playback_history_event(id, Some(&negative_listened)).is_err());

        let mut negative_duration = valid.clone();
        negative_duration.track_duration_ms = -1;
        assert!(validate_playback_history_event(id, Some(&negative_duration)).is_err());

        let mut exact_utf8_snap = valid.clone();
        exact_utf8_snap.snap_title = "é".repeat(128); // 256 UTF-8 bytes
        assert!(validate_playback_history_event(id, Some(&exact_utf8_snap)).is_ok());

        let mut long_utf8_snap = valid.clone();
        long_utf8_snap.snap_title = "é".repeat(129); // 258 UTF-8 bytes
        assert!(validate_playback_history_event(id, Some(&long_utf8_snap)).is_err());

        let mut long_snap = valid.clone();
        long_snap.snap_artist = "x".repeat(257);
        assert!(validate_playback_history_event(id, Some(&long_snap)).is_err());

        for bad_ext in [
            "[]",
            "[1,2,3]",
            "123",
            r#"{"a":{"b":{"c":{"d":{}}}}}"#,
            r#"{ "a": 1 }"#,
            r#"{"b":1,"a":2}"#,
            r#"{"a":1,"a":2}"#,
            r#"{"a":1e0}"#,
        ] {
            let mut candidate = valid.clone();
            candidate.ext_json = Some(bad_ext.into());
            assert!(
                validate_playback_history_event(id, Some(&candidate)).is_err(),
                "expected bad ext_json to fail: {bad_ext}"
            );
        }

        let mut canonical_sorted = valid.clone();
        canonical_sorted.ext_json = Some(r#"{"a":2,"b":[1,true,null]}"#.into());
        assert!(validate_playback_history_event(id, Some(&canonical_sorted)).is_ok());

        let mut oversized_ext = valid.clone();
        oversized_ext.ext_json = Some(format!(r#"{{"k":"{}"}}"#, "v".repeat(2045)));
        assert!(validate_playback_history_event(id, Some(&oversized_ext)).is_err());

        let mut bad_started = valid.clone();
        bad_started.started_at = "not-a-timestamp".into();
        assert!(validate_playback_history_event(id, Some(&bad_started)).is_err());

        let mut bad_ended = valid.clone();
        bad_ended.ended_at = "2026-13-40T99:00:00Z".into();
        assert!(validate_playback_history_event(id, Some(&bad_ended)).is_err());

        let mut inverted_times = valid.clone();
        inverted_times.started_at = "2026-12-15T10:05:00Z".into();
        inverted_times.ended_at = "2026-12-15T10:04:59Z".into();
        assert!(validate_playback_history_event(id, Some(&inverted_times)).is_err());

        for (valid_tz, expected_date, expected_hour) in [
            (-720, "2026-12-14", 22),
            (0, "2026-12-15", 10),
            (840, "2026-12-16", 0),
        ] {
            let mut candidate = valid.clone();
            candidate.local_tz_offset_min = valid_tz;
            candidate.local_date = expected_date.into();
            candidate.local_hour = expected_hour;
            assert!(validate_playback_history_event(id, Some(&candidate)).is_ok());
        }
        for bad_tz in [-840, -721, 841] {
            let mut candidate = valid.clone();
            candidate.local_tz_offset_min = bad_tz;
            assert!(
                validate_playback_history_event(id, Some(&candidate)).is_err(),
                "expected out-of-range tz offset to fail: {bad_tz}"
            );
        }

        let mut matching_offset = valid.clone();
        matching_offset.started_at = "2026-12-15T12:00:00+02:00".into();
        matching_offset.ended_at = "2026-12-15T12:03:00+02:00".into();
        matching_offset.local_tz_offset_min = 120;
        matching_offset.local_hour = 12;
        assert!(validate_playback_history_event(id, Some(&matching_offset)).is_ok());

        let mut mismatched_offset = matching_offset.clone();
        mismatched_offset.local_tz_offset_min = 0;
        assert!(validate_playback_history_event(id, Some(&mismatched_offset)).is_err());

        let mut mismatched_hour = matching_offset.clone();
        mismatched_hour.local_hour = 5;
        assert!(validate_playback_history_event(id, Some(&mismatched_hour)).is_err());

        let mut mismatched_date = matching_offset.clone();
        mismatched_date.local_date = "2026-12-14".into();
        assert!(validate_playback_history_event(id, Some(&mismatched_date)).is_err());
    }

    #[tokio::test]
    async fn playback_history_projection_marks_dirty_dates_on_insert_update_and_delete()
    -> anyhow::Result<()> {
        let db = fixtures::memory_database(Uuid::new_v4()).await?;
        let key = ObjectKey {
            collection: Collection::PlaybackHistoryEvents,
            id: Uuid::new_v4(),
        };

        let tx = db.begin().await?;
        RuneModel::project_on(
            &tx,
            &key,
            Some(&Payload::PlaybackHistoryEvent(sample_history_event(
                "2026-12-14",
            ))),
        )
        .await?;
        tx.commit().await?;

        let dirty: Vec<String> = history_dirty_dates::Entity::find()
            .order_by_asc(history_dirty_dates::Column::LocalDate)
            .all(&db)
            .await?
            .into_iter()
            .map(|row| row.local_date)
            .collect();
        assert_eq!(dirty, vec!["2026-12-14".to_owned()]);

        // Clear dirty dates and update the event to a different local_date; both dates must be marked.
        history_dirty_dates::Entity::delete_many().exec(&db).await?;
        let tx = db.begin().await?;
        RuneModel::project_on(
            &tx,
            &key,
            Some(&Payload::PlaybackHistoryEvent(sample_history_event(
                "2026-12-15",
            ))),
        )
        .await?;
        tx.commit().await?;

        let dirty: Vec<String> = history_dirty_dates::Entity::find()
            .order_by_asc(history_dirty_dates::Column::LocalDate)
            .all(&db)
            .await?
            .into_iter()
            .map(|row| row.local_date)
            .collect();
        assert_eq!(
            dirty,
            vec!["2026-12-14".to_owned(), "2026-12-15".to_owned()]
        );

        // Clear dirty dates and delete the event; the deleted event's date must be marked.
        history_dirty_dates::Entity::delete_many().exec(&db).await?;
        let tx = db.begin().await?;
        RuneModel::project_on(&tx, &key, None).await?;
        tx.commit().await?;

        let dirty: Vec<String> = history_dirty_dates::Entity::find()
            .order_by_asc(history_dirty_dates::Column::LocalDate)
            .all(&db)
            .await?
            .into_iter()
            .map(|row| row.local_date)
            .collect();
        assert_eq!(dirty, vec!["2026-12-15".to_owned()]);
        Ok(())
    }
}
