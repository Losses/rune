//! Invalidate the per-library Cosmos snapshot in the same transaction as its inputs.
use sea_orm_migration::{prelude::*, sea_orm::TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// The map's foreign key cascades file deletions. The other hooks cover membership
// changes where the point itself survives, including scans and sync writes.
// Don't invalidate on ordinary metadata edits or playback progress.
const HOOKS: &[(&str, &str)] = &[
    ("insert", "INSERT ON media_semantic_map_coords"),
    ("update", "UPDATE ON media_semantic_map_coords"),
    ("delete", "DELETE ON media_semantic_map_coords"),
    (
        "file",
        "UPDATE OF source_uuid, content_hash, content_size ON media_files
         WHEN (OLD.source_uuid IS NOT NEW.source_uuid
            OR OLD.content_hash IS NOT NEW.content_hash
            OR OLD.content_size IS NOT NEW.content_size)
         AND (EXISTS (SELECT 1 FROM media_semantic_map_coords WHERE file_id = NEW.id)
            OR EXISTS (SELECT 1 FROM media_analysis_semantic_tone WHERE file_id = NEW.id))",
    ),
    (
        "tone_insert",
        "INSERT ON media_analysis_semantic_tone
         WHEN EXISTS (SELECT 1 FROM media_semantic_map_coords WHERE file_id = NEW.file_id)",
    ),
    (
        "tone_delete",
        "DELETE ON media_analysis_semantic_tone
         WHEN EXISTS (SELECT 1 FROM media_semantic_map_coords WHERE file_id = OLD.file_id)",
    ),
    (
        "tone_update",
        "UPDATE OF file_id, analysis_version, source_hash, source_size ON media_analysis_semantic_tone
         WHEN (OLD.file_id IS NOT NEW.file_id OR OLD.analysis_version IS NOT NEW.analysis_version
            OR OLD.source_hash IS NOT NEW.source_hash OR OLD.source_size IS NOT NEW.source_size)
         AND EXISTS (SELECT 1 FROM media_semantic_map_coords WHERE file_id IN (OLD.file_id, NEW.file_id))",
    ),
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let tx = manager.get_connection().begin().await?;
        tx.execute_unprepared(
            "INSERT OR IGNORE INTO history_rollup_meta (key, value) VALUES ('cosmos_revision', '0');
             UPDATE history_rollup_meta SET value = 'partial:' || value
             WHERE key = 'cosmos_projection' AND value NOT LIKE 'partial:%'
               AND EXISTS (
                 SELECT 1 FROM media_semantic_map_coords m JOIN media_files f ON f.id = m.file_id
                 WHERE m.pipeline_sha256 = history_rollup_meta.value AND m.track_uuid <> f.source_uuid
               );",
        )
        .await?;
        // SeaQuery has no trigger builder. Only a changed identity or a missing
        // local point needs a backfill. Imported coordinates remain untouched.
        for (name, event) in HOOKS {
            let invalidate = match *name {
                // A restored recording can make an old prediction usable again
                // even if the previous full scan found no point to project.
                "file" => "UPDATE history_rollup_meta SET value = 'partial:' || value
                           WHERE key = 'cosmos_projection' AND value NOT LIKE 'partial:%'
                           AND (NOT EXISTS (SELECT 1 FROM media_semantic_map_coords WHERE file_id = NEW.id)
                             OR (OLD.source_uuid IS NOT NEW.source_uuid AND value =
                                (SELECT pipeline_sha256 FROM media_semantic_map_coords WHERE file_id = NEW.id)));",
                "delete" => "UPDATE history_rollup_meta SET value = 'partial:' || value
                             WHERE key = 'cosmos_projection' AND value = OLD.pipeline_sha256
                             AND EXISTS (SELECT 1 FROM media_files WHERE id = OLD.file_id);",
                _ => "",
            };
            tx.execute_unprepared(&format!(
                "CREATE TRIGGER IF NOT EXISTS cosmos_{name} AFTER {event} BEGIN
                     UPDATE history_rollup_meta SET value = value + 1 WHERE key = 'cosmos_revision';
                     {invalidate}
                 END"
            ))
            .await?;
        }
        tx.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let tx = manager.get_connection().begin().await?;
        for (name, _) in HOOKS {
            tx.execute_unprepared(&format!("DROP TRIGGER IF EXISTS cosmos_{name}"))
                .await?;
        }
        tx.execute_unprepared("DELETE FROM history_rollup_meta WHERE key = 'cosmos_revision'")
            .await?;
        tx.commit().await
    }
}
