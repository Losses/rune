use anyhow::{Context, Result};
use log::warn;
use sea_orm::entity::prelude::*;
use sea_orm::sqlx::{self, Row, sqlite::SqliteRow};

use crate::connection::{MainDbConnection, RecommendationDbConnection};
use crate::entities::media_files;

use super::analysis::get_percentile_analysis_result;

/// The `n` vectors closest to `query` by Euclidean distance, nearest first.
///
/// The search is exact. Distances are the plain (not squared) Euclidean
/// distance, equal distances are ordered by file id. Returns fewer than `n`
/// results when there are not enough vectors.
fn nearest(vectors: &[(u32, [f32; 61])], query: &[f32; 61], n: usize) -> Vec<(u32, f32)> {
    if n == 0 || vectors.is_empty() {
        return Vec::new();
    }

    let mut candidates: Vec<(f32, u32)> = vectors
        .iter()
        .map(|(id, vector)| {
            let squared: f32 = vector
                .iter()
                .zip(query)
                .map(|(a, b)| (a - b) * (a - b))
                .sum();
            (squared, *id)
        })
        .collect();

    let order = |a: &(f32, u32), b: &(f32, u32)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
    if n < candidates.len() {
        candidates.select_nth_unstable_by(n - 1, order);
        candidates.truncate(n);
    }
    candidates.sort_unstable_by(order);

    candidates
        .into_iter()
        .map(|(squared, id)| (id, squared.sqrt()))
        .collect()
}

/// Get recommendations for a given item.
///
/// # Arguments
/// * `recommend_db` - The in-memory vectors of all analysed tracks.
/// * `item_id` - The ID of the item for which to get recommendations.
/// * `n` - The number of recommendations to retrieve.
///
/// # Returns
/// * `Result<Vec<(u32, f32)>>` - Up to `n` recommended item IDs and their distances,
///   nearest first, with equal distances ordered by ascending file ID. The seed
///   has distance 0, but can be excluded when the count cuts off tied tracks.
///   Returns an empty list when `n` is 0. Fails if the item has no analysis data,
///   including when `n` is 0.
pub fn get_recommendation_by_file_id(
    recommend_db: &RecommendationDbConnection,
    item_id: i32,
    n: usize,
) -> Result<Vec<(u32, f32)>> {
    let item_id: u32 = item_id
        .try_into()
        .with_context(|| "Failed to convert item_id to u32")?;

    let vectors = recommend_db.vectors();
    let index = vectors
        .binary_search_by_key(&item_id, |(id, _)| *id)
        .ok()
        .with_context(|| "No results found for the given item_id")?;

    Ok(nearest(&vectors, &vectors[index].1, n))
}

/// Get recommendations for a feature vector.
///
/// # Arguments
/// * `recommend_db` - The in-memory vectors of all analysed tracks.
/// * `feature_vector` - The point to search around.
/// * `n` - The number of recommendations to retrieve.
///
/// # Returns
/// * `Result<Vec<(u32, f32)>>` - Recommended item IDs and their distances,
///   nearest first. Empty if there is no analysis data or `n` is 0.
pub fn get_recommendation_by_parameter(
    recommend_db: &RecommendationDbConnection,
    feature_vector: [f32; 61],
    n: usize,
) -> Result<Vec<(u32, f32)>> {
    Ok(nearest(&recommend_db.vectors(), &feature_vector, n))
}

/// Query selecting `media_analysis.file_id` followed by all 61 feature columns
/// in the exact order expected by `impl From<AggregatedAnalysisResult> for [f32; 61]`.
const LOAD_RECOMMENDATION_VECTORS_SQL: &str = "\
SELECT media_analysis.file_id, \
media_analysis.rms, \
media_analysis.zcr, \
media_analysis.energy, \
media_analysis.spectral_centroid, \
media_analysis.spectral_flatness, \
media_analysis.spectral_slope, \
media_analysis.spectral_rolloff, \
media_analysis.spectral_spread, \
media_analysis.spectral_skewness, \
media_analysis.spectral_kurtosis, \
media_analysis.chroma0, \
media_analysis.chroma1, \
media_analysis.chroma2, \
media_analysis.chroma3, \
media_analysis.chroma4, \
media_analysis.chroma5, \
media_analysis.chroma6, \
media_analysis.chroma7, \
media_analysis.chroma8, \
media_analysis.chroma9, \
media_analysis.chroma10, \
media_analysis.chroma11, \
media_analysis.perceptual_spread, \
media_analysis.perceptual_sharpness, \
media_analysis.perceptual_loudness0, \
media_analysis.perceptual_loudness1, \
media_analysis.perceptual_loudness2, \
media_analysis.perceptual_loudness3, \
media_analysis.perceptual_loudness4, \
media_analysis.perceptual_loudness5, \
media_analysis.perceptual_loudness6, \
media_analysis.perceptual_loudness7, \
media_analysis.perceptual_loudness8, \
media_analysis.perceptual_loudness9, \
media_analysis.perceptual_loudness10, \
media_analysis.perceptual_loudness11, \
media_analysis.perceptual_loudness12, \
media_analysis.perceptual_loudness13, \
media_analysis.perceptual_loudness14, \
media_analysis.perceptual_loudness15, \
media_analysis.perceptual_loudness16, \
media_analysis.perceptual_loudness17, \
media_analysis.perceptual_loudness18, \
media_analysis.perceptual_loudness19, \
media_analysis.perceptual_loudness20, \
media_analysis.perceptual_loudness21, \
media_analysis.perceptual_loudness22, \
media_analysis.perceptual_loudness23, \
media_analysis.mfcc0, \
media_analysis.mfcc1, \
media_analysis.mfcc2, \
media_analysis.mfcc3, \
media_analysis.mfcc4, \
media_analysis.mfcc5, \
media_analysis.mfcc6, \
media_analysis.mfcc7, \
media_analysis.mfcc8, \
media_analysis.mfcc9, \
media_analysis.mfcc10, \
media_analysis.mfcc11, \
media_analysis.mfcc12 \
FROM media_analysis \
JOIN media_files ON media_files.id = media_analysis.file_id \
WHERE media_analysis.analysis_version = ? \
AND media_analysis.source_hash = media_files.content_hash \
AND media_analysis.source_size = media_files.content_size";

/// Decode one feature value: the column's `f64` as `f32`, NULL as 0, and
/// `None` for a value that is not a finite `f32` (not finite, which
/// `media_analysis::Model` could not read either, or too large for `f32`).
fn decode_feature(value: Option<f64>) -> Option<f32> {
    match value {
        None => Some(0.0),
        Some(value) => Some(value as f32).filter(|value| value.is_finite()),
    }
}

fn decode_vector_row(row: &SqliteRow) -> Result<(u32, [f32; 61])> {
    let file_id: i32 = row.try_get(0)?;
    let file_id: u32 = file_id
        .try_into()
        .with_context(|| format!("Invalid file id {file_id}"))?;

    let mut vector = [0f32; 61];
    for (i, slot) in vector.iter_mut().enumerate() {
        let value: Option<f64> = row.try_get(i + 1)?;
        *slot = decode_feature(value).with_context(|| format!("Invalid value in column {i}"))?;
    }
    Ok((file_id, vector))
}

/// Read the current analysis data of `main_db` into the recommendation store.
///
/// Only `file_id` and the feature columns are read, straight into floats.
/// An analysis is current only while its recorded content identity matches
/// the file; rows without one are not eligible. Rows that cannot be converted
/// (e.g. a negative file id) are skipped with a warning. If the data cannot be
/// read at all, the error is returned and the store keeps its previous
/// vectors.
pub(crate) async fn load_recommendation_vectors(
    main_db: &MainDbConnection,
    recommend_db: &RecommendationDbConnection,
) -> Result<()> {
    let rows = sqlx::query(LOAD_RECOMMENDATION_VECTORS_SQL)
        .bind(analysis::CURRENT_ANALYSIS_VERSION)
        .fetch_all(main_db.get_sqlite_connection_pool())
        .await
        .with_context(|| "Failed to read analysis data")?;

    let mut vectors = Vec::with_capacity(rows.len());
    for row in &rows {
        match decode_vector_row(row) {
            Ok(entry) => vectors.push(entry),
            Err(e) => warn!("Skipping an analysis row for recommendations: {e:#}"),
        }
    }

    recommend_db.replace(vectors);
    Ok(())
}

/// Sync the recommendation store with the analysis data.
///
/// Reads all of `media_analysis` and replaces the in-memory vectors, so added
/// and removed analysis rows are both reflected. If the data cannot be read,
/// the error is returned and the previous vectors are kept.
///
/// # Arguments
/// * `main_db` - A reference to the database connection.
/// * `recommend_db` - The in-memory vectors of all analysed tracks.
///
/// # Returns
/// * `Result<()>` - A result indicating success or failure.
pub async fn sync_recommendation(
    main_db: &MainDbConnection,
    recommend_db: &RecommendationDbConnection,
) -> Result<()> {
    load_recommendation_vectors(main_db, recommend_db).await
}

pub async fn get_recommendation_by_percentile(
    main_db: &MainDbConnection,
    recommend_db: &RecommendationDbConnection,
    total_groups: usize,
    group_index: usize,
) -> Result<Vec<(u32, f32)>> {
    let p = 1.0 / (total_groups + 2) as f64 * (group_index + 1) as f64;

    let virtual_point = get_percentile_analysis_result(main_db, p).await?;
    let total_files = media_files::Entity::find()
        .count(main_db)
        .await
        .with_context(|| "Unable to get total files")? as usize;

    get_recommendation_by_parameter(recommend_db, virtual_point, total_files / total_groups)
}

#[cfg(test)]
mod tests {
    use rand::rngs::StdRng;
    use rand::{RngExt, SeedableRng};

    use super::*;

    fn random_vectors(count: u32, seed: u64) -> Vec<(u32, [f32; 61])> {
        let mut rng = StdRng::seed_from_u64(seed);
        (1..=count)
            .map(|id| {
                let mut vector = [0f32; 61];
                for x in vector.iter_mut() {
                    *x = rng.random_range(-1.0..1.0);
                }
                (id, vector)
            })
            .collect()
    }

    fn naive(vectors: &[(u32, [f32; 61])], query: &[f32; 61], n: usize) -> Vec<(u32, f32)> {
        let mut all: Vec<(u32, f32)> = vectors
            .iter()
            .map(|(id, v)| {
                let d: f32 = v.iter().zip(query).map(|(a, b)| (a - b) * (a - b)).sum();
                (*id, d.sqrt())
            })
            .collect();
        all.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        all.truncate(n);
        all
    }

    fn store(vectors: Vec<(u32, [f32; 61])>) -> RecommendationDbConnection {
        let db = RecommendationDbConnection::new();
        db.replace(vectors);
        db
    }

    #[test]
    fn matches_naive_reference_on_random_data() {
        let vectors = random_vectors(500, 1);
        let db = store(vectors.clone());
        let queries = random_vectors(20, 2);
        for (_, query) in queries {
            for n in [1, 10, 30, 499] {
                assert_eq!(
                    get_recommendation_by_parameter(&db, query, n).unwrap(),
                    naive(&vectors, &query, n)
                );
            }
        }
    }

    #[test]
    fn results_are_ascending_and_plain_euclidean() {
        let mut a = [0f32; 61];
        let mut b = [0f32; 61];
        a[0] = 3.0;
        b[0] = 1.0;
        let db = store(vec![(1, a), (2, b)]);
        let result = get_recommendation_by_parameter(&db, [0f32; 61], 2).unwrap();
        assert_eq!(result, vec![(2, 1.0), (1, 3.0)]);
    }

    #[test]
    fn equal_distances_are_ordered_by_file_id() {
        let db = store(vec![
            (9, [1.0; 61]),
            (3, [1.0; 61]),
            (5, [1.0; 61]),
            (1, [2.0; 61]),
        ]);
        let result = get_recommendation_by_parameter(&db, [1.0; 61], 3).unwrap();
        assert_eq!(
            result.iter().map(|r| r.0).collect::<Vec<_>>(),
            vec![3, 5, 9]
        );
        assert_eq!(
            get_recommendation_by_file_id(&db, 5, 1).unwrap(),
            vec![(3, 0.0)]
        );
        let result = get_recommendation_by_file_id(&db, 5, 10).unwrap();
        assert_eq!(
            result.iter().map(|r| r.0).collect::<Vec<_>>(),
            vec![3, 5, 9, 1]
        );
    }

    #[test]
    fn n_larger_than_count_returns_everything() {
        let db = store(random_vectors(7, 3));
        assert_eq!(
            get_recommendation_by_parameter(&db, [0f32; 61], 1000)
                .unwrap()
                .len(),
            7
        );
    }

    #[test]
    fn n_zero_and_empty_store_give_empty_results() {
        let db = store(random_vectors(7, 3));
        assert!(
            get_recommendation_by_parameter(&db, [0f32; 61], 0)
                .unwrap()
                .is_empty()
        );
        assert!(get_recommendation_by_file_id(&db, 1, 0).unwrap().is_empty());

        let empty = RecommendationDbConnection::new();
        assert!(
            get_recommendation_by_parameter(&empty, [0f32; 61], 10)
                .unwrap()
                .is_empty()
        );
        assert!(get_recommendation_by_file_id(&empty, 1, 10).is_err());
    }

    #[test]
    fn by_file_id_includes_the_item_itself_first() {
        let vectors = random_vectors(50, 4);
        let db = store(vectors.clone());
        let result = get_recommendation_by_file_id(&db, 7, 5).unwrap();
        assert_eq!(result[0], (7, 0.0));
        assert_eq!(result, naive(&vectors, &vectors[6].1, 5));
    }

    #[test]
    fn by_file_id_fails_for_unknown_or_negative_ids() {
        let db = store(random_vectors(5, 5));
        assert!(get_recommendation_by_file_id(&db, 99, 3).is_err());
        assert!(get_recommendation_by_file_id(&db, -1, 3).is_err());
    }

    #[test]
    fn replace_reflects_added_and_removed_vectors() {
        let db = store(vec![(1, [0.0; 61]), (2, [1.0; 61])]);
        assert_eq!(
            get_recommendation_by_parameter(&db, [0.0; 61], 10)
                .unwrap()
                .len(),
            2
        );

        db.replace(vec![(2, [1.0; 61]), (3, [0.0; 61]), (4, [0.5; 61])]);
        let ids: Vec<u32> = get_recommendation_by_parameter(&db, [0.0; 61], 10)
            .unwrap()
            .iter()
            .map(|r| r.0)
            .collect();
        assert_eq!(ids, vec![3, 4, 2]);

        db.replace(Vec::new());
        assert!(
            get_recommendation_by_parameter(&db, [0.0; 61], 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn replace_keeps_the_last_vector_of_a_duplicate_id() {
        let db = store(vec![(1, [5.0; 61]), (1, [0.0; 61])]);
        assert_eq!(db.vectors().len(), 1);
        assert_eq!(
            get_recommendation_by_parameter(&db, [0.0; 61], 1).unwrap(),
            vec![(1, 0.0)]
        );
    }

    #[test]
    fn features_decode_to_f32_with_null_as_zero() {
        assert_eq!(decode_feature(None), Some(0.0));
        assert_eq!(decode_feature(Some(0.25)), Some(0.25));
        assert_eq!(decode_feature(Some(-1e-3)), Some(-1e-3f64 as f32));
        assert_eq!(decode_feature(Some(f64::NAN)), None);
        assert_eq!(decode_feature(Some(f64::INFINITY)), None);
        assert_eq!(decode_feature(Some(1e300)), None);
        assert_eq!(decode_feature(Some(-1e300)), None);
    }
}
