//! Native-Rust exact L2-normalized embedding k-NN matching Rune `RecommendationDbConnection`,
//! accelerated with Rune's `fearless_simd = "1.2.0"` over a contiguous flat embedding buffer.
//!
//! Distances are cosine distance (`1 - dot(a, b)`) with ties broken strictly by ascending `file_id`.

use std::collections::HashMap;

use crate::simd_kernels::{SimdKernels, global_kernels};

/// L2-normalize a slice in place, scaling by `max_abs` first
/// to prevent sum-of-squares overflow on large finite magnitudes.
pub fn l2_normalize_in_place(v: &mut [f32]) {
    let max_abs = v.iter().map(|x| x.abs()).fold(0.0_f32, f32::max);
    if !max_abs.is_finite() || max_abs <= 1e-30 {
        v.fill(0.0);
        return;
    }
    let inv_scale = 1.0 / max_abs;
    for x in v.iter_mut() {
        *x *= inv_scale;
    }
    let kernels = global_kernels();
    let norm = kernels.dot_f32(v, v).sqrt();
    if norm <= 1e-12 {
        v.fill(0.0);
    } else {
        kernels.scale_f32(v, 1.0 / norm);
    }
}

/// L2-normalize a slice into a unit-length `Vec<f32>`, scaling by `max_abs` first
/// to prevent sum-of-squares overflow on large finite magnitudes.
pub fn l2_normalize(v: &[f32]) -> Vec<f32> {
    let mut out = v.to_vec();
    l2_normalize_in_place(&mut out);
    out
}

/// Exact in-memory L2-normalized k-NN index sorted by ascending `file_id`,
/// stored as a cache-contiguous flat `[n_items * dim]` buffer for SIMD scans.
#[derive(Debug, Clone)]
pub struct CalibratedKnn {
    dim: usize,
    ids: Vec<u32>,
    vectors: Vec<f32>,
}

impl CalibratedKnn {
    /// Build a new index from `(file_id, embedding)` pairs, L2-normalizing each vector.
    ///
    /// When mixed embedding dimensions are present, selects the most frequent non-zero
    /// dimension (tie-breaking by largest dimension) rather than letting the first row lock it.
    pub fn new(items: Vec<(u32, Vec<f32>)>) -> Self {
        let mut counts = HashMap::<usize, usize>::new();
        for (_, v) in &items {
            if !v.is_empty() {
                *counts.entry(v.len()).or_insert(0) += 1;
            }
        }
        let dim = counts
            .into_iter()
            .max_by(|(d1, c1), (d2, c2)| c1.cmp(c2).then_with(|| d1.cmp(d2)))
            .map(|(d, _)| d)
            .unwrap_or(0);
        Self::new_with_dim(dim, items)
    }

    /// Build a new index explicitly restricted to `dim`-dimensional embeddings.
    pub fn new_with_dim(dim: usize, items: Vec<(u32, Vec<f32>)>) -> Self {
        if dim == 0 {
            return Self {
                dim: 0,
                ids: Vec::new(),
                vectors: Vec::new(),
            };
        }
        let mut entries: Vec<(u32, Vec<f32>)> =
            items.into_iter().filter(|(_, v)| v.len() == dim).collect();
        entries.sort_unstable_by_key(|(id, _)| *id);

        let mut ids = Vec::with_capacity(entries.len());
        let mut vectors = Vec::with_capacity(entries.len() * dim);
        for (id, v) in entries {
            ids.push(id);
            let start = vectors.len();
            vectors.extend_from_slice(&v);
            l2_normalize_in_place(&mut vectors[start..start + dim]);
        }
        Self { dim, ids, vectors }
    }

    /// Build a new index directly from parallel `ids` and a contiguous flat `[n * dim]` buffer,
    /// normalizing each `dim`-sized vector in place without per-item allocations.
    pub fn from_flat(dim: usize, mut ids: Vec<u32>, mut vectors: Vec<f32>) -> Self {
        if dim == 0 || ids.is_empty() || vectors.len() != ids.len() * dim {
            return Self {
                dim,
                ids: Vec::new(),
                vectors: Vec::new(),
            };
        }
        if !ids.windows(2).all(|w| w[0] <= w[1]) {
            let mut order: Vec<usize> = (0..ids.len()).collect();
            order.sort_unstable_by_key(|&i| ids[i]);
            let mut sorted_ids = Vec::with_capacity(ids.len());
            let mut sorted_vectors = Vec::with_capacity(vectors.len());
            for i in order {
                sorted_ids.push(ids[i]);
                let start = i * dim;
                sorted_vectors.extend_from_slice(&vectors[start..start + dim]);
            }
            ids = sorted_ids;
            vectors = sorted_vectors;
        }
        for slice in vectors.chunks_exact_mut(dim) {
            l2_normalize_in_place(slice);
        }
        Self { dim, ids, vectors }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Return up to `k` nearest `(file_id, cosine_distance)` pairs, nearest first,
    /// with equal distances broken by ascending `file_id` (matching Rune `recommendation.rs`).
    pub fn nearest(&self, query: &[f32], k: usize) -> Vec<(u32, f32)> {
        self.nearest_with_kernels(query, k, global_kernels())
    }

    /// Same as `nearest`, using an explicit `SimdKernels` backend (e.g. `SimdKernels::scalar()`).
    pub fn nearest_with_kernels(
        &self,
        query: &[f32],
        k: usize,
        kernels: &SimdKernels,
    ) -> Vec<(u32, f32)> {
        if k == 0 || self.ids.is_empty() || query.len() != self.dim || self.dim == 0 {
            return Vec::new();
        }
        let max_abs = query.iter().map(|x| x.abs()).fold(0.0_f32, f32::max);
        let q = if !max_abs.is_finite() || max_abs <= 1e-30 {
            vec![0.0; query.len()]
        } else {
            let inv_scale = 1.0 / max_abs;
            let mut scaled: Vec<f32> = query.iter().map(|&x| x * inv_scale).collect();
            let norm = kernels.dot_f32(&scaled, &scaled).sqrt();
            if norm <= 1e-12 {
                scaled.fill(0.0);
            } else {
                kernels.scale_f32(&mut scaled, 1.0 / norm);
            }
            scaled
        };

        kernels.batch_cosine_dist_top_k_f32(&q, &self.vectors, &self.ids, self.dim, k)
    }

    /// Query nearest neighbors for an indexed `file_id`, optionally excluding itself.
    pub fn nearest_by_id(
        &self,
        file_id: u32,
        k: usize,
        exclude_self: bool,
    ) -> Option<Vec<(u32, f32)>> {
        let idx = self.ids.binary_search(&file_id).ok()?;
        let fetch = if exclude_self { k.saturating_add(1) } else { k };
        let q = &self.vectors[idx * self.dim..(idx + 1) * self.dim];
        let mut res = self.nearest(q, fetch);
        if exclude_self {
            res.retain(|(id, _)| *id != file_id);
            res.truncate(k);
        }
        Some(res)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_tie_breaking_by_ascending_file_id() {
        let knn = CalibratedKnn::new(vec![
            (10, vec![1.0, 0.0]),
            (2, vec![1.0, 0.0]),
            (5, vec![1.0, 0.0]),
            (1, vec![0.0, 1.0]),
        ]);
        let top3 = knn.nearest(&[1.0, 0.0], 3);
        let ids: Vec<u32> = top3.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec![2, 5, 10]);
        assert!(top3[0].1 < 1e-6);
    }

    #[test]
    fn l2_normalize_handles_huge_values_without_overflow() {
        let huge = [3.0e25_f32, 4.0e25_f32];
        let unit = l2_normalize(&huge);
        assert!(unit.iter().all(|v| v.is_finite()));
        assert!((unit[0] - 0.6).abs() < 1e-5);
        assert!((unit[1] - 0.8).abs() < 1e-5);
    }

    #[test]
    fn batch_cosine_top_k_matches_full_sort_and_scalar_parity() {
        let dim = 64usize;
        let n = 250usize;
        let items: Vec<(u32, Vec<f32>)> = (0..n)
            .map(|i| {
                let id = ((n - i) * 3) as u32;
                let v: Vec<f32> = (0..dim)
                    .map(|j| ((i as f32) * 0.13 + (j as f32) * 0.29).sin())
                    .collect();
                (id, v)
            })
            .collect();
        let knn = CalibratedKnn::new(items);
        let query: Vec<f32> = (0..dim).map(|j| ((j as f32) * 0.19).cos()).collect();
        let simd = SimdKernels::new();
        let scalar = SimdKernels::scalar();

        assert!(knn.nearest(&query, 0).is_empty());

        for k in [1usize, 10, 50, n, n + 20] {
            let got_simd = knn.nearest_with_kernels(&query, k, &simd);
            let got_scalar = knn.nearest_with_kernels(&query, k, &scalar);
            assert_eq!(got_simd.len(), k.min(n));
            assert_eq!(got_simd.len(), got_scalar.len());
            for ((id_a, d_a), (id_b, d_b)) in got_simd.iter().zip(got_scalar.iter()) {
                assert_eq!(id_a, id_b);
                assert!((d_a - d_b).abs() < 1e-5, "simd={d_a} scalar={d_b}");
            }
        }
    }
}
