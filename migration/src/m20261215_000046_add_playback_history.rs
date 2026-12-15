use sea_orm_migration::prelude::*;

use super::m20230701_000001_create_media_files_table::MediaFiles;

#[derive(DeriveMigrationName)]
pub struct Migration;

const IDX_PHE_DATE_STARTED: &str = "idx_phe_date_started";
const IDX_PHE_TRACK_DATE: &str = "idx_phe_track_date";
const IDX_PHE_HOUR_DATE_TRACK: &str = "idx_phe_hour_date_track";
const IDX_PHE_SESSION: &str = "idx_phe_session";
const IDX_PHE_SKIPPED_DATE: &str = "idx_phe_skipped_date";
const IDX_HDR_YEAR_MONTH: &str = "idx_hdr_year_month";
const IDX_HMTR_TRACK_COV: &str = "idx_hmtr_track_cov";
const IDX_HS_DATE_DURATION: &str = "idx_hs_date_duration";
const IDX_MSMC_PIPELINE: &str = "idx_msmc_pipeline";
const IDX_MSMC_TRACK_SECTOR: &str = "idx_msmc_track_sector";
const IDX_MAST_FILE_VER_TONE: &str = "idx_mast_file_ver_tone";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // 1. playback_history_events (no SQLite CHECK on enum strings for forward compatibility)
        manager
            .create_table(
                Table::create()
                    .table(PlaybackHistoryEvents::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::Id)
                            .integer()
                            .not_null()
                            .auto_increment()
                            .primary_key(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::EventUuid)
                            .text()
                            .not_null()
                            .unique_key(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::MediaSourceKind)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::TrackKey)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::ContentHash)
                            .text()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::DeviceId)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::StartedAt)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::EndedAt)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::LocalTzOffsetMin)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::LocalDate)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::LocalHour)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::ListenedMs)
                            .big_integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::TrackDurationMs)
                            .big_integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::Outcome)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::SourceContext)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::SourceEntityUuid)
                            .text()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::SessionId)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::SnapTitle)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::SnapArtist)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(PlaybackHistoryEvents::SnapAlbum)
                            .text()
                            .not_null(),
                    )
                    .col(ColumnDef::new(PlaybackHistoryEvents::ExtJson).text().null())
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_PHE_DATE_STARTED)
                    .table(PlaybackHistoryEvents::Table)
                    .col(PlaybackHistoryEvents::LocalDate)
                    .col(PlaybackHistoryEvents::StartedAt)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_PHE_TRACK_DATE)
                    .table(PlaybackHistoryEvents::Table)
                    .col(PlaybackHistoryEvents::TrackKey)
                    .col(PlaybackHistoryEvents::LocalDate)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_PHE_HOUR_DATE_TRACK)
                    .table(PlaybackHistoryEvents::Table)
                    .col(PlaybackHistoryEvents::LocalHour)
                    .col(PlaybackHistoryEvents::LocalDate)
                    .col(PlaybackHistoryEvents::TrackKey)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_PHE_SESSION)
                    .table(PlaybackHistoryEvents::Table)
                    .col(PlaybackHistoryEvents::SessionId)
                    .col(PlaybackHistoryEvents::StartedAt)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_PHE_SKIPPED_DATE)
                    .table(PlaybackHistoryEvents::Table)
                    .col(PlaybackHistoryEvents::LocalDate)
                    .col(PlaybackHistoryEvents::ListenedMs)
                    .and_where(Expr::col(PlaybackHistoryEvents::Outcome).eq("skipped"))
                    .to_owned(),
            )
            .await?;

        // 2. history_daily_rollups
        manager
            .create_table(
                Table::create()
                    .table(HistoryDailyRollups::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(HistoryDailyRollups::LocalDate)
                            .text()
                            .not_null()
                            .primary_key(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::LocalYear)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::LocalMonth)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::LocalDow)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::Plays)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::ListenedMs)
                            .big_integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::CompletedPlays)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::SkippedPlays)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::PartialPlays)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::TopAlbumUuid)
                            .text()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::TopTrackKey)
                            .text()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::HourlyPlaysBlob)
                            .blob()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::SourceCountsBlob)
                            .blob()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryDailyRollups::UpdatedAt)
                            .text()
                            .not_null(),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_HDR_YEAR_MONTH)
                    .table(HistoryDailyRollups::Table)
                    .col(HistoryDailyRollups::LocalYear)
                    .col(HistoryDailyRollups::LocalMonth)
                    .col(HistoryDailyRollups::LocalDate)
                    .to_owned(),
            )
            .await?;

        // 3. history_monthly_track_rollups (WITHOUT ROWID)
        manager
            .create_table(
                Table::create()
                    .table(HistoryMonthlyTrackRollups::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::YearMonth)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::TrackKey)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::Plays)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::ListenedMs)
                            .big_integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::CompletedPlays)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::SkippedPlays)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::FirstLocalDate)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::FirstStartedAt)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::SnapArtist)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistoryMonthlyTrackRollups::SnapAlbum)
                            .text()
                            .not_null(),
                    )
                    .primary_key(
                        Index::create()
                            .col(HistoryMonthlyTrackRollups::YearMonth)
                            .col(HistoryMonthlyTrackRollups::TrackKey),
                    )
                    // RAW SQL JUSTIFICATION: SeaQuery `TableCreateStatement` has no typed `WITHOUT ROWID` builder method.
                    .extra("WITHOUT ROWID")
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_HMTR_TRACK_COV)
                    .table(HistoryMonthlyTrackRollups::Table)
                    .col(HistoryMonthlyTrackRollups::TrackKey)
                    .col(HistoryMonthlyTrackRollups::FirstLocalDate)
                    .col(HistoryMonthlyTrackRollups::Plays)
                    .col(HistoryMonthlyTrackRollups::ListenedMs)
                    .to_owned(),
            )
            .await?;

        // 4. history_sessions
        manager
            .create_table(
                Table::create()
                    .table(HistorySessions::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(HistorySessions::SessionId)
                            .text()
                            .not_null()
                            .primary_key(),
                    )
                    .col(ColumnDef::new(HistorySessions::DeviceId).text().not_null())
                    .col(ColumnDef::new(HistorySessions::LocalDate).text().not_null())
                    .col(ColumnDef::new(HistorySessions::StartedAt).text().not_null())
                    .col(ColumnDef::new(HistorySessions::EndedAt).text().not_null())
                    .col(ColumnDef::new(HistorySessions::Plays).integer().not_null())
                    .col(
                        ColumnDef::new(HistorySessions::ListenedMs)
                            .big_integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(HistorySessions::SkippedPlays)
                            .integer()
                            .not_null(),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_HS_DATE_DURATION)
                    .table(HistorySessions::Table)
                    .col(HistorySessions::LocalDate)
                    .col((HistorySessions::ListenedMs, IndexOrder::Desc))
                    .to_owned(),
            )
            .await?;

        // 5. media_semantic_map_coords
        manager
            .create_table(
                Table::create()
                    .table(MediaSemanticMapCoords::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::FileId)
                            .integer()
                            .not_null()
                            .primary_key(),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::TrackUuid)
                            .text()
                            .not_null()
                            .unique_key(),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::PipelineSha256)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::ProjectionVersion)
                            .integer()
                            .not_null()
                            .default(1),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::TaxonomyVersion)
                            .integer()
                            .not_null()
                            .default(1),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::SectorId)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::SectorConfidence)
                            .double()
                            .not_null()
                            .default(0.0),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::CoordsBlob)
                            .blob()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::SaeTopAtomsBlob)
                            .blob()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::SaeConceptsBlob)
                            .blob()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::NeighborsBlob)
                            .blob()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaSemanticMapCoords::UpdatedAt)
                            .text()
                            .not_null(),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_media_semantic_map_coords_file_id")
                            .from(
                                MediaSemanticMapCoords::Table,
                                MediaSemanticMapCoords::FileId,
                            )
                            .to(MediaFiles::Table, MediaFiles::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_MSMC_PIPELINE)
                    .table(MediaSemanticMapCoords::Table)
                    .col(MediaSemanticMapCoords::PipelineSha256)
                    .col(MediaSemanticMapCoords::ProjectionVersion)
                    .col(MediaSemanticMapCoords::TaxonomyVersion)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_MSMC_TRACK_SECTOR)
                    .table(MediaSemanticMapCoords::Table)
                    .col(MediaSemanticMapCoords::TrackUuid)
                    .col(MediaSemanticMapCoords::SectorId)
                    .to_owned(),
            )
            .await?;

        // 6. history_dirty_dates
        manager
            .create_table(
                Table::create()
                    .table(HistoryDirtyDates::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(HistoryDirtyDates::LocalDate)
                            .text()
                            .not_null()
                            .primary_key(),
                    )
                    .to_owned(),
            )
            .await?;

        // 7. history_rollup_meta
        manager
            .create_table(
                Table::create()
                    .table(HistoryRollupMeta::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(HistoryRollupMeta::Key)
                            .text()
                            .not_null()
                            .primary_key(),
                    )
                    .col(ColumnDef::new(HistoryRollupMeta::Value).text().not_null())
                    .to_owned(),
            )
            .await?;

        // 8. Covering index on existing media_analysis_semantic_tone
        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(IDX_MAST_FILE_VER_TONE)
                    .table(Alias::new("media_analysis_semantic_tone"))
                    .col(Alias::new("file_id"))
                    .col(Alias::new("analysis_version"))
                    .col(Alias::new("bpm"))
                    .col(Alias::new("tones_json"))
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_MAST_FILE_VER_TONE)
                    .table(Alias::new("media_analysis_semantic_tone"))
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .if_exists()
                    .table(HistoryRollupMeta::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .if_exists()
                    .table(HistoryDirtyDates::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_MSMC_TRACK_SECTOR)
                    .table(MediaSemanticMapCoords::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_MSMC_PIPELINE)
                    .table(MediaSemanticMapCoords::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .if_exists()
                    .table(MediaSemanticMapCoords::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_HS_DATE_DURATION)
                    .table(HistorySessions::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .if_exists()
                    .table(HistorySessions::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_HMTR_TRACK_COV)
                    .table(HistoryMonthlyTrackRollups::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .if_exists()
                    .table(HistoryMonthlyTrackRollups::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_HDR_YEAR_MONTH)
                    .table(HistoryDailyRollups::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .if_exists()
                    .table(HistoryDailyRollups::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_PHE_SKIPPED_DATE)
                    .table(PlaybackHistoryEvents::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_PHE_SESSION)
                    .table(PlaybackHistoryEvents::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_PHE_HOUR_DATE_TRACK)
                    .table(PlaybackHistoryEvents::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_PHE_TRACK_DATE)
                    .table(PlaybackHistoryEvents::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(IDX_PHE_DATE_STARTED)
                    .table(PlaybackHistoryEvents::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .if_exists()
                    .table(PlaybackHistoryEvents::Table)
                    .to_owned(),
            )
            .await?;

        Ok(())
    }
}

#[derive(DeriveIden)]
enum PlaybackHistoryEvents {
    Table,
    Id,
    EventUuid,
    MediaSourceKind,
    TrackKey,
    ContentHash,
    DeviceId,
    StartedAt,
    EndedAt,
    LocalTzOffsetMin,
    LocalDate,
    LocalHour,
    ListenedMs,
    TrackDurationMs,
    Outcome,
    SourceContext,
    SourceEntityUuid,
    SessionId,
    SnapTitle,
    SnapArtist,
    SnapAlbum,
    ExtJson,
}

#[derive(DeriveIden)]
enum HistoryDailyRollups {
    Table,
    LocalDate,
    LocalYear,
    LocalMonth,
    LocalDow,
    Plays,
    ListenedMs,
    CompletedPlays,
    SkippedPlays,
    PartialPlays,
    TopAlbumUuid,
    TopTrackKey,
    HourlyPlaysBlob,
    SourceCountsBlob,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum HistoryMonthlyTrackRollups {
    Table,
    YearMonth,
    TrackKey,
    Plays,
    ListenedMs,
    CompletedPlays,
    SkippedPlays,
    FirstLocalDate,
    FirstStartedAt,
    SnapArtist,
    SnapAlbum,
}

#[derive(DeriveIden)]
enum HistorySessions {
    Table,
    SessionId,
    DeviceId,
    LocalDate,
    StartedAt,
    EndedAt,
    Plays,
    ListenedMs,
    SkippedPlays,
}

#[derive(DeriveIden)]
enum MediaSemanticMapCoords {
    Table,
    FileId,
    TrackUuid,
    PipelineSha256,
    ProjectionVersion,
    TaxonomyVersion,
    SectorId,
    SectorConfidence,
    CoordsBlob,
    SaeTopAtomsBlob,
    SaeConceptsBlob,
    NeighborsBlob,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum HistoryDirtyDates {
    Table,
    LocalDate,
}

#[derive(DeriveIden)]
enum HistoryRollupMeta {
    Table,
    Key,
    Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm as sea_orm_migration_sea_orm;
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database, Statement};
    use sea_orm_migration::{MigrationTrait, MigratorTrait};

    async fn fully_migrated_database() -> sea_orm_migration_sea_orm::DatabaseConnection {
        let _ = crate::initialize_node_id("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::Migrator::up(&db, None).await.unwrap();
        db
    }

    async fn sqlite_master_sql(
        db: &sea_orm_migration_sea_orm::DatabaseConnection,
        kind: &str,
        name: &str,
    ) -> Option<String> {
        // RAW SQL JUSTIFICATION: sqlite_master is a SQLite catalog table inspected only in tests.
        db.query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT sql FROM sqlite_master WHERE type = ? AND name = ?",
            [kind.into(), name.into()],
        ))
        .await
        .unwrap()
        .and_then(|row| row.try_get_by_index::<Option<String>>(0).unwrap())
    }

    #[tokio::test]
    async fn playback_history_migration_applies_idempotently_and_rolls_back() {
        let db = fully_migrated_database().await;
        let manager = SchemaManager::new(&db);

        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();

        for table in [
            "playback_history_events",
            "history_daily_rollups",
            "history_monthly_track_rollups",
            "history_sessions",
            "media_semantic_map_coords",
            "history_dirty_dates",
            "history_rollup_meta",
        ] {
            assert!(
                manager.has_table(table).await.unwrap(),
                "expected table {table} to exist"
            );
        }

        let phe_sql = sqlite_master_sql(&db, "table", "playback_history_events")
            .await
            .unwrap();
        assert!(
            !phe_sql.to_uppercase().contains("CHECK"),
            "playback_history_events must not use SQLite CHECK constraints: {phe_sql}"
        );

        let monthly_sql = sqlite_master_sql(&db, "table", "history_monthly_track_rollups")
            .await
            .unwrap();
        assert!(
            monthly_sql.to_uppercase().contains("WITHOUT ROWID"),
            "history_monthly_track_rollups must be WITHOUT ROWID: {monthly_sql}"
        );

        let skipped_idx = sqlite_master_sql(&db, "index", IDX_PHE_SKIPPED_DATE)
            .await
            .unwrap();
        assert!(
            skipped_idx.contains("WHERE") && skipped_idx.contains("'skipped'"),
            "expected partial WHERE clause on {IDX_PHE_SKIPPED_DATE}: {skipped_idx}"
        );

        for index in [
            IDX_PHE_DATE_STARTED,
            IDX_PHE_TRACK_DATE,
            IDX_PHE_HOUR_DATE_TRACK,
            IDX_PHE_SESSION,
            IDX_PHE_SKIPPED_DATE,
            IDX_HDR_YEAR_MONTH,
            IDX_HMTR_TRACK_COV,
            IDX_HS_DATE_DURATION,
            IDX_MSMC_PIPELINE,
            IDX_MSMC_TRACK_SECTOR,
            IDX_MAST_FILE_VER_TONE,
        ] {
            assert!(
                sqlite_master_sql(&db, "index", index).await.is_some(),
                "expected index {index} to exist"
            );
        }

        Migration.down(&manager).await.unwrap();

        for table in [
            "playback_history_events",
            "history_daily_rollups",
            "history_monthly_track_rollups",
            "history_sessions",
            "media_semantic_map_coords",
            "history_dirty_dates",
            "history_rollup_meta",
        ] {
            assert!(
                !manager.has_table(table).await.unwrap(),
                "expected table {table} to be dropped"
            );
        }
        assert!(
            sqlite_master_sql(&db, "index", IDX_MAST_FILE_VER_TONE)
                .await
                .is_none(),
            "expected index {IDX_MAST_FILE_VER_TONE} to be dropped"
        );
    }
}
