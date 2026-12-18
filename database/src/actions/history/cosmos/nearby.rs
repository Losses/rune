//! Compact, immutable ranking data for a single library's displayed map.

use anyhow::Result;
use sea_orm::{ConnectionTrait, DatabaseConnection, QuerySelect};

use super::{
    ActiveCosmosPipeline, LOCAL_COSMOS_PIPELINE, active_cosmos_query, cosmos_revision,
    decode_sae_concepts_blob, ensure_local_projections, projection,
};
use crate::entities::media_semantic_map_coords::Column;

const TRAIT_COUNT: usize = 8;
const NEARBY_COUNT: usize = 7;
const COSINE_EPSILON: f64 = 1e-6;

/// Raw amplitudes are needed because an additive change to the seed has to
/// precede normalization. Keep these in file order for stable similarity ties.
#[derive(Debug, Clone)]
struct NearbyTraits {
    file_id: i32,
    values: [f32; TRAIT_COUNT],
    norm: f64,
}

impl NearbyTraits {
    fn new(file_id: i32, values: [f32; TRAIT_COUNT]) -> Self {
        let norm = values
            .iter()
            .map(|&v| f64::from(v).powi(2))
            .sum::<f64>()
            .sqrt();
        Self {
            file_id,
            values,
            norm: norm + COSINE_EPSILON,
        }
    }
}

/// One match. The UI only needs the file ID in ranking order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CosmosNeighbor {
    pub file_id: i32,
    pub score: f32,
}

/// A contiguous vector of the eight raw trait levels and norm per analyzed
/// track. No strings or per-track heap allocations survive a map query.
#[derive(Debug, Default)]
pub struct CosmosNearbyIndex {
    traits: Vec<NearbyTraits>,
    revision: Option<u64>,
    covers_local_map: bool,
}

impl CosmosNearbyIndex {
    /// Read the traits alone when a caller has not opened the full map first.
    pub async fn load(db: &DatabaseConnection, pipeline: &ActiveCosmosPipeline) -> Result<Self> {
        if pipeline == &*LOCAL_COSMOS_PIPELINE {
            ensure_local_projections(db).await?;
        }
        let mut index = Self::default();
        index.capture_revision(db, pipeline).await?;
        let rows: Vec<(i32, Vec<u8>)> = active_cosmos_query(pipeline)
            .select_only()
            .column(Column::FileId)
            .column(Column::SaeConceptsBlob)
            .into_tuple()
            .all(db)
            .await?;
        index.reserve(rows.len());
        for (id, blob) in rows {
            index.push(id, &blob);
        }
        Ok(index)
    }

    /// Check a snapshot against its original library without rescanning the map.
    pub async fn is_current(&self, db: &impl ConnectionTrait) -> Result<bool> {
        Ok(self.revision == Some(cosmos_revision(db).await?))
    }

    // Preview counts all mapped tracks, including unrankable corrupt traits.
    // Use the indexed IDs only if all active local rows survived decoding.
    pub(super) fn local_ids(&self, revision: u64) -> Option<Vec<i32>> {
        (self.covers_local_map && self.revision == Some(revision))
            .then(|| self.traits.iter().map(|entry| entry.file_id).collect())
    }

    // Capture before reading traits. A concurrent edit can make the snapshot
    // expire early, but can never label old traits with a newer revision.
    pub(super) async fn capture_revision(
        &mut self,
        db: &impl sea_orm::ConnectionTrait,
        pipeline: &ActiveCosmosPipeline,
    ) -> Result<()> {
        let revision = cosmos_revision(db).await?;
        self.covers_local_map = pipeline == &*LOCAL_COSMOS_PIPELINE;
        if !self.covers_local_map || projection::is_complete(db).await? {
            self.revision = Some(revision);
        }
        Ok(())
    }

    pub(super) fn reserve(&mut self, count: usize) {
        self.traits.reserve(count);
    }

    pub(super) fn push(&mut self, file_id: i32, blob: &[u8]) {
        // An imported, corrupt or differently dimensioned prediction must
        // never turn into a valid zero-vector seed.
        if let Ok(concepts) = decode_sae_concepts_blob(blob)
            && let Ok(values) = concepts.as_slice().try_into()
        {
            self.traits.push(NearbyTraits::new(file_id, values));
        } else {
            self.covers_local_map = false;
        }
    }

    /// Return up to seven other tracks closest to the selected track's traits.
    /// Each preference adds or subtracts 0.48 on the seed before computing the
    /// cosine. A missing analysis is distinct from an analyzed all-zero vector.
    pub fn nearby(&self, seed_file_id: i32, weights: &[(usize, i8)]) -> Vec<CosmosNeighbor> {
        let Ok(seed_idx) = self
            .traits
            .binary_search_by_key(&seed_file_id, |row| row.file_id)
        else {
            return Vec::new();
        };
        let seed = &self.traits[seed_idx];
        let mut preference = [0_i8; TRAIT_COUNT];
        for &(idx, value) in weights {
            if let Some(weight) = preference.get_mut(idx) {
                *weight = value.clamp(-1, 1);
            }
        }
        let query: [f64; TRAIT_COUNT] = std::array::from_fn(|k| {
            (f64::from(seed.values[k]) + 0.48 * f64::from(preference[k])).max(0.0)
        });
        let norm = query.iter().map(|v| v * v).sum::<f64>().sqrt() + COSINE_EPSILON;
        // active_cosmos_query orders by file id. Insert after tied neighbors so
        // the result matches a stable descending sort with constant extra space.
        let mut best: Vec<(i32, f64)> = Vec::with_capacity(NEARBY_COUNT);
        for candidate in &self.traits {
            if candidate.file_id == seed_file_id {
                continue;
            }
            let dot = query
                .iter()
                .zip(&candidate.values)
                .map(|(&a, &b)| a * f64::from(b))
                .sum::<f64>();
            let score = dot / (norm * candidate.norm);
            if best.len() == NEARBY_COUNT && score <= best[NEARBY_COUNT - 1].1 {
                continue;
            }
            let place = best.partition_point(|&(_, previous)| previous >= score);
            if place < NEARBY_COUNT {
                if best.len() == NEARBY_COUNT {
                    best.pop();
                }
                best.insert(place, (candidate.file_id, score));
            }
        }
        best.into_iter()
            .map(|(file_id, score)| CosmosNeighbor {
                file_id,
                score: score as f32,
            })
            .collect()
    }
}
