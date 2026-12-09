//! Pure-Rust Rune SQLite Migration 44 (`media_analysis_semantic_tone`) schema contract & MixOperator glue.
//!
//! Design invariants:
//! - Chronologically ordered after Migration 43 (`m20261202_000043`)
//! - 100% local-only derived table (never added to CRDT sync `Collection`)
//! - Enforces Migration 38 content-identity gate (`INNER JOIN media_files` on
//!   `source_hash = content_hash AND source_size = content_size` with non-NULL provenance)
//! - Provides `MixOperator` `ParameterKind::Text` glue for `pipe::semantic_tone`, `filter::tone`,
//!   `filter::tag`, and `pipe::semantic_dsl`.

use crate::dsl::{DslError, Expr, RuneMixClause, clause_to_dsl};

pub const LEGACY_ANALYSIS_VERSION: i32 = 2;
pub const CURRENT_ANALYSIS_VERSION: i32 = 3;
pub const MIGRATION_44_NAME: &str = "m20261208_000044_add_media_analysis_semantic_tone";

/// Local-only DDL for Rune Migration 44 (`media_analysis_semantic_tone`).
pub const CREATE_MEDIA_ANALYSIS_SEMANTIC_TONE_SQL: &str = "\
CREATE TABLE IF NOT EXISTS media_analysis_semantic_tone (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id INTEGER NOT NULL REFERENCES media_files(id) ON DELETE CASCADE,
    analysis_version INTEGER NOT NULL,
    source_hash TEXT NOT NULL,
    source_size BIGINT NOT NULL,
    source_uuid TEXT NOT NULL DEFAULT 'local',
    model_sha256 TEXT NOT NULL,
    bpm REAL NOT NULL,
    bpm_confidence REAL NOT NULL,
    feel_hz REAL NOT NULL,
    key_id INTEGER NOT NULL DEFAULT 0,
    tones_json TEXT NOT NULL,
    channels_json TEXT NOT NULL,
    tags_json TEXT NOT NULL,
    embedding_dim INTEGER NOT NULL,
    embedding_blob BLOB NOT NULL,
    updated_at TEXT NOT NULL
);";

pub const CREATE_MEDIA_ANALYSIS_SEMANTIC_TONE_INDEX_SQL: &str = "\
CREATE UNIQUE INDEX IF NOT EXISTS idx_media_analysis_semantic_tone_file_version
    ON media_analysis_semantic_tone(file_id, analysis_version);";

/// Read query enforcing Rune Migration 38 content-identity INNER JOIN gate.
pub const SELECT_CURRENT_SEMANTIC_TONE_SQL: &str = "\
SELECT
    ms.file_id, ms.analysis_version, ms.source_hash, ms.source_size, ms.source_uuid,
    ms.model_sha256, ms.bpm, ms.bpm_confidence, ms.feel_hz, ms.key_id,
    ms.tones_json, ms.channels_json, ms.tags_json,
    ms.embedding_dim, ms.embedding_blob
FROM media_analysis_semantic_tone AS ms
INNER JOIN media_files AS mf ON mf.id = ms.file_id
WHERE ms.analysis_version = ?1
  AND ms.source_hash IS NOT NULL
  AND ms.source_size IS NOT NULL
  AND ms.source_hash = mf.content_hash
  AND ms.source_size = mf.content_size
ORDER BY ms.file_id ASC;";

/// Upsert statement for writing verified Semantic Tone v3 analysis rows.
pub const UPSERT_SEMANTIC_TONE_SQL: &str = "\
INSERT INTO media_analysis_semantic_tone (
    file_id, analysis_version, source_hash, source_size, source_uuid,
    model_sha256, bpm, bpm_confidence, feel_hz, key_id,
    tones_json, channels_json, tags_json,
    embedding_dim, embedding_blob, updated_at
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
ON CONFLICT(file_id, analysis_version) DO UPDATE SET
    source_hash = excluded.source_hash,
    source_size = excluded.source_size,
    source_uuid = excluded.source_uuid,
    model_sha256 = excluded.model_sha256,
    bpm = excluded.bpm,
    bpm_confidence = excluded.bpm_confidence,
    feel_hz = excluded.feel_hz,
    key_id = excluded.key_id,
    tones_json = excluded.tones_json,
    channels_json = excluded.channels_json,
    tags_json = excluded.tags_json,
    embedding_dim = excluded.embedding_dim,
    embedding_blob = excluded.embedding_blob,
    updated_at = excluded.updated_at;";

/// Row struct mirroring `media_analysis_semantic_tone` for Rune `database/` integration.
#[derive(Debug, Clone)]
pub struct SemanticToneAnalysisRow {
    pub file_id: i32,
    pub analysis_version: i32,
    pub source_hash: String,
    pub source_size: i64,
    pub source_uuid: String,
    pub model_sha256: String,
    pub bpm: f32,
    pub bpm_confidence: f32,
    pub feel_hz: f32,
    pub key_id: i32,
    pub embedding: Vec<f32>,
}

impl SemanticToneAnalysisRow {
    /// Enforce Migration 38 provenance and finiteness invariants before persistence.
    pub fn validate(&self) -> Result<(), String> {
        if self.source_hash.trim().is_empty() || self.source_size < 0 {
            return Err(
                "Migration 38 requires non-empty source_hash and non-negative source_size"
                    .to_owned(),
            );
        }
        if self.model_sha256.trim().is_empty() {
            return Err("Migration 44 requires non-empty model_sha256".to_owned());
        }
        if self.embedding.is_empty() || !self.embedding.iter().all(|v| v.is_finite()) {
            return Err("Embedding must be non-empty and finite".to_owned());
        }
        if !(self.bpm.is_finite() && self.bpm_confidence.is_finite() && self.feel_hz.is_finite()) {
            return Err("Tempo scalars must be finite".to_owned());
        }
        Ok(())
    }
}

/// Pack a finite `f32` slice into little-endian bytes for SQLite `BLOB` storage.
pub fn pack_f32_blob(values: &[f32]) -> Result<Vec<u8>, String> {
    if !values.iter().all(|v| v.is_finite()) {
        return Err("Cannot pack non-finite f32 slice".to_owned());
    }
    let mut out = Vec::with_capacity(values.len() * 4);
    for &v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    Ok(out)
}

/// Unpack little-endian SQLite `BLOB` bytes into `Vec<f32>`, checking alignment & finiteness.
pub fn unpack_f32_blob(blob: &[u8], expected_dim: Option<usize>) -> Result<Vec<f32>, String> {
    if !blob.len().is_multiple_of(4) {
        return Err(format!("BLOB length {} is not a multiple of 4", blob.len()));
    }
    let count = blob.len() / 4;
    if let Some(exp) = expected_dim
        && count != exp
    {
        return Err(format!("Expected {exp} f32 values, got {count}"));
    }
    let mut out = Vec::with_capacity(count);
    for &chunk in blob.as_chunks::<4>().0 {
        let v = f32::from_le_bytes(chunk);
        if !v.is_finite() {
            return Err("Unpacked non-finite f32 from BLOB".to_owned());
        }
        out.push(v);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Rune MixOperator (`ParameterKind::Text`) Extension Glue
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SemanticToneMixOp {
    PipeSemanticTone,
    FilterTone,
    FilterTag,
    PipeSemanticDsl,
}

impl SemanticToneMixOp {
    pub const ALL: [Self; 4] = [
        Self::PipeSemanticTone,
        Self::FilterTone,
        Self::FilterTag,
        Self::PipeSemanticDsl,
    ];

    pub fn syntax(self) -> &'static str {
        match self {
            Self::PipeSemanticTone => "pipe::semantic_tone",
            Self::FilterTone => "filter::tone",
            Self::FilterTag => "filter::tag",
            Self::PipeSemanticDsl => "pipe::semantic_dsl",
        }
    }

    pub fn from_syntax(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.syntax() == text)
    }

    pub fn to_clause(self, parameter: impl Into<String>) -> RuneMixClause {
        RuneMixClause {
            operator: self.syntax().to_owned(),
            parameter: parameter.into(),
        }
    }

    /// Parse a Semantic Tone MixOperator parameter into a `dsl::Expr` (stripping optional `,min_prob`).
    pub fn parse_to_dsl(self, parameter: &str) -> Result<(Expr, Option<f64>), DslError> {
        match self {
            Self::PipeSemanticTone | Self::FilterTag => {
                if let Some((head, tail)) = parameter.rsplit_once(',')
                    && let Ok(min_prob) = tail.trim().parse::<f64>()
                {
                    if !min_prob.is_finite() || !(0.0..=1.0).contains(&min_prob) {
                        return Err(DslError(format!(
                            "Invalid min_prob '{tail}': must be finite and within 0.0..=1.0"
                        )));
                    }
                    let expr = clause_to_dsl(&self.to_clause(head.trim()))?;
                    return Ok((expr, Some(min_prob)));
                }
                let expr = clause_to_dsl(&self.to_clause(parameter.trim()))?;
                Ok((expr, None))
            }
            Self::FilterTone | Self::PipeSemanticDsl => {
                let expr = clause_to_dsl(&self.to_clause(parameter.trim()))?;
                Ok((expr, None))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_roundtrip_and_provenance_validation() {
        let emb = vec![0.5f32, -0.5, 0.5, 0.5];
        let blob = pack_f32_blob(&emb).unwrap();
        let unpacked = unpack_f32_blob(&blob, Some(4)).unwrap();
        assert_eq!(unpacked, emb);

        let valid_row = SemanticToneAnalysisRow {
            file_id: 1,
            analysis_version: CURRENT_ANALYSIS_VERSION,
            source_hash: "blake3_abc".to_owned(),
            source_size: 4096,
            source_uuid: "local".to_owned(),
            model_sha256: "e85f3fef479012e42c058bc00af1942534bd5127197b44d8d506f04e27894cbc"
                .to_owned(),
            bpm: 120.0,
            bpm_confidence: 0.9,
            feel_hz: 5.0,
            key_id: 0,
            embedding: emb,
        };
        assert!(valid_row.validate().is_ok());

        let invalid_row = SemanticToneAnalysisRow {
            source_hash: "".to_owned(),
            ..valid_row
        };
        assert!(invalid_row.validate().is_err());
    }

    #[test]
    fn mix_operator_glue_parses_optional_min_prob() {
        let (expr, min_p) = SemanticToneMixOp::PipeSemanticTone
            .parse_to_dsl("night,0.5")
            .unwrap();
        assert_eq!(expr.to_dsl(), "CHANNEL(\"night\")");
        assert_eq!(min_p, Some(0.5));

        let (tag_expr, tag_p) = SemanticToneMixOp::FilterTag
            .parse_to_dsl("genre:citypop,0.4")
            .unwrap();
        assert_eq!(tag_expr.to_dsl(), "TAG(\"citypop\", \"genre\")");
        assert_eq!(tag_p, Some(0.4));

        assert!(SELECT_CURRENT_SEMANTIC_TONE_SQL.contains("INNER JOIN media_files"));
        assert!(SELECT_CURRENT_SEMANTIC_TONE_SQL.contains("ms.source_hash = mf.content_hash"));
        assert!(SELECT_CURRENT_SEMANTIC_TONE_SQL.contains("ms.source_size = mf.content_size"));

        for bad in ["night,NaN", "night,inf", "night,1.5", "night,-0.1"] {
            assert!(
                SemanticToneMixOp::PipeSemanticTone
                    .parse_to_dsl(bad)
                    .is_err(),
                "Expected error for invalid min_prob '{bad}'"
            );
        }
    }
}
