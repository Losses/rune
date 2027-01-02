//! SIMD-accelerated linear algebra & vector kernels using Rune's `fearless_simd = "1.2.0"`.
//!
//! No SIMD types escape this module. A single runtime `Level::new()` dispatch is cached once
//! via `OnceLock`, and every kernel has an explicit scalar counterpart for parity testing and
//! head-to-head benchmarking.

use std::sync::OnceLock;

#[cfg(feature = "simd")]
use fearless_simd::{Level, dispatch, prelude::*};

/// Runtime-dispatched SIMD kernel handle (select once per process/engine).
#[derive(Debug, Clone, Copy)]
pub struct SimdKernels {
    #[cfg(feature = "simd")]
    level: Level,
    use_simd: bool,
}

impl Default for SimdKernels {
    fn default() -> Self {
        Self::new()
    }
}

impl SimdKernels {
    /// Auto-detect the best CPU SIMD level (`AVX2`/`FMA`/`NEON`/`SSE4.2` via `fearless_simd`).
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "simd")]
            level: Level::new(),
            use_simd: cfg!(feature = "simd"),
        }
    }

    /// Force pure scalar execution (for parity verification and benchmarking).
    pub fn scalar() -> Self {
        Self {
            #[cfg(feature = "simd")]
            level: Level::baseline(),
            use_simd: false,
        }
    }

    /// Human-readable name of the active dispatch backend.
    pub fn backend_name(&self) -> String {
        if !self.use_simd {
            return "scalar".to_owned();
        }
        #[cfg(feature = "simd")]
        {
            format!("fearless_simd({:?})", self.level)
        }
        #[cfg(not(feature = "simd"))]
        {
            "scalar".to_owned()
        }
    }

    /// Dot product `sum_i a[i] * b[i]`.
    pub fn dot_f32(&self, a: &[f32], b: &[f32]) -> f32 {
        debug_assert_eq!(a.len(), b.len());
        #[cfg(feature = "simd")]
        if self.use_simd {
            return dispatch!(self.level, simd => dot_kernel(simd, a, b));
        }
        dot_scalar(a, b)
    }

    /// Squared Euclidean distance `sum_i (a[i] - b[i])^2`.
    pub fn l2_distance_sq_f32(&self, a: &[f32], b: &[f32]) -> f32 {
        debug_assert_eq!(a.len(), b.len());
        #[cfg(feature = "simd")]
        if self.use_simd {
            return dispatch!(self.level, simd => l2_dist_sq_kernel(simd, a, b));
        }
        l2_dist_sq_scalar(a, b)
    }

    /// Matrix-vector multiply `y[o] = bias[o] + dot(x, weight[o * in_dim .. (o + 1) * in_dim])`.
    ///
    /// Dispatches once outside the outer loop so SIMD detection is amortized over all `out_dim` rows.
    pub fn matvec_f32(
        &self,
        x: &[f32],
        weight: &[f32],
        bias: &[f32],
        out_dim: usize,
        in_dim: usize,
    ) -> Vec<f32> {
        let mut out = Vec::with_capacity(out_dim);
        self.matvec_f32_into(x, weight, bias, out_dim, in_dim, &mut out);
        out
    }

    /// Matrix-vector multiply writing into a reusable output buffer `out`.
    pub fn matvec_f32_into(
        &self,
        x: &[f32],
        weight: &[f32],
        bias: &[f32],
        out_dim: usize,
        in_dim: usize,
        out: &mut Vec<f32>,
    ) {
        debug_assert_eq!(x.len(), in_dim);
        debug_assert_eq!(bias.len(), out_dim);
        debug_assert_eq!(weight.len(), out_dim * in_dim);
        #[cfg(feature = "simd")]
        if self.use_simd {
            dispatch!(self.level, simd => matvec_kernel_into(simd, x, weight, bias, out_dim, in_dim, out));
            return;
        }
        matvec_scalar_into(x, weight, bias, out_dim, in_dim, out);
    }

    /// Standardize `out[i] = (finite(features[i]) - mean[i]) / max(std[i], eps)`.
    pub fn zscore_f32(&self, features: &[f32], mean: &[f32], std: &[f32], eps: f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(features.len());
        let mut sanitize_scratch = Vec::new();
        self.zscore_f32_into(features, mean, std, eps, &mut out, &mut sanitize_scratch);
        out
    }

    /// Standardize into a reusable output buffer `out`, using `sanitize_scratch` only if any input is non-finite.
    pub fn zscore_f32_into(
        &self,
        features: &[f32],
        mean: &[f32],
        std: &[f32],
        eps: f32,
        out: &mut Vec<f32>,
        sanitize_scratch: &mut Vec<f32>,
    ) {
        debug_assert_eq!(features.len(), mean.len());
        debug_assert_eq!(features.len(), std.len());
        #[cfg(feature = "simd")]
        if self.use_simd {
            // Sanitize non-finite inputs into a contiguous buffer only when needed.
            if features.iter().all(|v| v.is_finite()) {
                dispatch!(self.level, simd => zscore_kernel_into(simd, features, mean, std, eps, out));
                return;
            }
            sanitize_scratch.clear();
            sanitize_scratch.extend(
                features
                    .iter()
                    .map(|&v| if v.is_finite() { v } else { 0.0 }),
            );
            dispatch!(self.level, simd => zscore_kernel_into(simd, sanitize_scratch, mean, std, eps, out));
            return;
        }
        zscore_scalar_into(features, mean, std, eps, out);
    }

    /// In-place L2 normalization with `norm.max(eps)` floor.
    pub fn l2_normalize_f32(&self, v: &mut [f32], eps: f32) {
        #[cfg(feature = "simd")]
        if self.use_simd {
            dispatch!(self.level, simd => l2_normalize_kernel(simd, v, eps));
            return;
        }
        l2_normalize_scalar(v, eps);
    }

    /// In-place scaling `v[i] *= scale` without recomputing the vector norm.
    pub fn scale_f32(&self, v: &mut [f32], scale: f32) {
        #[cfg(feature = "simd")]
        if self.use_simd {
            dispatch!(self.level, simd => scale_kernel(simd, v, scale));
            return;
        }
        for x in v {
            *x *= scale;
        }
    }

    /// Batch cosine distances `1 - clamp(dot(query, row), -1, 1)` over a contiguous
    /// `[n_items, dim]` matrix of unit-normalized vectors (single SIMD dispatch for all rows).
    pub fn batch_cosine_dist_f32(&self, query: &[f32], matrix: &[f32], dim: usize) -> Vec<f32> {
        debug_assert_eq!(query.len(), dim);
        debug_assert_eq!(matrix.len() % dim, 0);
        #[cfg(feature = "simd")]
        if self.use_simd {
            return dispatch!(self.level, simd => batch_cosine_dist_kernel(simd, query, matrix, dim));
        }
        let n_items = matrix.len() / dim;
        let mut out = Vec::with_capacity(n_items);
        for i in 0..n_items {
            let row = &matrix[i * dim..(i + 1) * dim];
            let dot = dot_scalar(query, row);
            out.push((1.0_f32 - dot.clamp(-1.0, 1.0)).max(0.0));
        }
        out
    }

    /// Single-pass Top-K cosine distance search over a contiguous `[n_items, dim]` matrix
    /// of unit-normalized vectors using a bounded max-heap (single SIMD dispatch, O(K) memory).
    /// Ties are broken strictly by ascending `id`.
    pub fn batch_cosine_dist_top_k_f32(
        &self,
        query: &[f32],
        matrix: &[f32],
        ids: &[u32],
        dim: usize,
        k: usize,
    ) -> Vec<(u32, f32)> {
        debug_assert_eq!(query.len(), dim);
        debug_assert_eq!(matrix.len(), ids.len() * dim);
        if k == 0 || ids.is_empty() || dim == 0 {
            return Vec::new();
        }
        #[cfg(feature = "simd")]
        if self.use_simd {
            return dispatch!(self.level, simd => batch_cosine_dist_top_k_kernel(simd, query, matrix, ids, dim, k));
        }
        batch_cosine_dist_top_k_scalar(query, matrix, ids, dim, k)
    }
}

#[derive(Copy, Clone, Debug)]
struct CosineHeapEntry {
    dist: f32,
    id: u32,
}

impl PartialEq for CosineHeapEntry {
    fn eq(&self, other: &Self) -> bool {
        self.dist.total_cmp(&other.dist).is_eq() && self.id == other.id
    }
}

impl Eq for CosineHeapEntry {}

impl PartialOrd for CosineHeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CosineHeapEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.dist
            .total_cmp(&other.dist)
            .then_with(|| self.id.cmp(&other.id))
    }
}

fn batch_cosine_dist_top_k_scalar(
    query: &[f32],
    matrix: &[f32],
    ids: &[u32],
    dim: usize,
    k: usize,
) -> Vec<(u32, f32)> {
    let cap = k.min(ids.len());
    let mut heap = std::collections::BinaryHeap::with_capacity(cap);
    for (i, &id) in ids.iter().enumerate() {
        let row = &matrix[i * dim..(i + 1) * dim];
        let dot = dot_scalar(query, row);
        let dist = (1.0_f32 - dot.clamp(-1.0, 1.0)).max(0.0);
        let entry = CosineHeapEntry { dist, id };
        if heap.len() < cap {
            heap.push(entry);
        } else if let Some(mut top) = heap.peek_mut()
            && entry < *top
        {
            *top = entry;
        }
    }
    heap.into_sorted_vec()
        .into_iter()
        .map(|e| (e.id, e.dist))
        .collect()
}

static GLOBAL_KERNELS: OnceLock<SimdKernels> = OnceLock::new();

/// Process-wide cached `SimdKernels` instance.
pub fn global_kernels() -> &'static SimdKernels {
    GLOBAL_KERNELS.get_or_init(SimdKernels::new)
}

/// Process-wide `fearless_simd` dot product.
pub fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    global_kernels().dot_f32(a, b)
}

/// Process-wide `fearless_simd` squared L2 distance.
pub fn l2_distance_sq_f32(a: &[f32], b: &[f32]) -> f32 {
    global_kernels().l2_distance_sq_f32(a, b)
}

/// Process-wide `fearless_simd` matrix-vector multiply with bias.
pub fn matvec_f32(
    x: &[f32],
    weight: &[f32],
    bias: &[f32],
    out_dim: usize,
    in_dim: usize,
) -> Vec<f32> {
    global_kernels().matvec_f32(x, weight, bias, out_dim, in_dim)
}

/// Process-wide `fearless_simd` z-score standardization.
pub fn zscore_f32(features: &[f32], mean: &[f32], std: &[f32], eps: f32) -> Vec<f32> {
    global_kernels().zscore_f32(features, mean, std, eps)
}

/// Process-wide `fearless_simd` in-place L2 normalization.
pub fn l2_normalize_f32(v: &mut [f32], eps: f32) {
    global_kernels().l2_normalize_f32(v, eps);
}

// ---------------------------------------------------------------------------
// Scalar reference implementations
// ---------------------------------------------------------------------------

pub fn dot_scalar(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = 0.0_f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        acc += x * y;
    }
    acc
}

pub fn l2_dist_sq_scalar(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = 0.0_f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let d = x - y;
        acc += d * d;
    }
    acc
}

pub fn matvec_scalar_into(
    x: &[f32],
    weight: &[f32],
    bias: &[f32],
    out_dim: usize,
    in_dim: usize,
    out: &mut Vec<f32>,
) {
    out.clear();
    out.reserve(out_dim);
    for (o, &b) in bias.iter().enumerate().take(out_dim) {
        let row = &weight[o * in_dim..(o + 1) * in_dim];
        out.push(b + dot_scalar(x, row));
    }
}

pub fn matvec_scalar(
    x: &[f32],
    weight: &[f32],
    bias: &[f32],
    out_dim: usize,
    in_dim: usize,
) -> Vec<f32> {
    let mut out = Vec::with_capacity(out_dim);
    matvec_scalar_into(x, weight, bias, out_dim, in_dim, &mut out);
    out
}

pub fn zscore_scalar_into(
    features: &[f32],
    mean: &[f32],
    std: &[f32],
    eps: f32,
    out: &mut Vec<f32>,
) {
    out.clear();
    out.reserve(features.len());
    for ((&f, &m), &s) in features.iter().zip(mean.iter()).zip(std.iter()) {
        let v = if f.is_finite() { f } else { 0.0 };
        out.push((v - m) / s.max(eps));
    }
}

pub fn zscore_scalar(features: &[f32], mean: &[f32], std: &[f32], eps: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(features.len());
    zscore_scalar_into(features, mean, std, eps, &mut out);
    out
}

pub fn l2_normalize_scalar(v: &mut [f32], eps: f32) {
    let norm = dot_scalar(v, v).sqrt().max(eps);
    let inv = 1.0 / norm;
    for x in v.iter_mut() {
        *x *= inv;
    }
}

// ---------------------------------------------------------------------------
// fearless_simd 1.2.0 kernels
// ---------------------------------------------------------------------------

#[cfg(feature = "simd")]
#[inline(always)]
fn hsum_f32s<S: Simd>(v: S::f32s) -> f32 {
    let n = S::f32s::LEN;
    let mut lanes = [0.0_f32; 32];
    v.store_slice(&mut lanes[..n]);
    let mut s = 0.0_f32;
    for &x in &lanes[..n] {
        s += x;
    }
    s
}

#[cfg(feature = "simd")]
#[inline(always)]
fn dot_kernel<S: Simd>(simd: S, a: &[f32], b: &[f32]) -> f32 {
    let n = S::f32s::LEN;
    let len = a.len();
    let end2 = (len / (2 * n)) * (2 * n);
    let end1 = (len / n) * n;

    let mut acc0 = S::f32s::splat(simd, 0.0);
    let mut acc1 = S::f32s::splat(simd, 0.0);
    let mut i = 0;
    while i < end2 {
        let a0 = S::f32s::from_slice(simd, &a[i..i + n]);
        let b0 = S::f32s::from_slice(simd, &b[i..i + n]);
        acc0 = a0.mul_add(b0, acc0);

        let a1 = S::f32s::from_slice(simd, &a[i + n..i + 2 * n]);
        let b1 = S::f32s::from_slice(simd, &b[i + n..i + 2 * n]);
        acc1 = a1.mul_add(b1, acc1);
        i += 2 * n;
    }
    let mut acc = acc0 + acc1;
    while i < end1 {
        let av = S::f32s::from_slice(simd, &a[i..i + n]);
        let bv = S::f32s::from_slice(simd, &b[i..i + n]);
        acc = av.mul_add(bv, acc);
        i += n;
    }
    let mut sum = hsum_f32s::<S>(acc);
    for j in end1..len {
        sum += a[j] * b[j];
    }
    sum
}

#[cfg(feature = "simd")]
#[inline(always)]
fn l2_dist_sq_kernel<S: Simd>(simd: S, a: &[f32], b: &[f32]) -> f32 {
    let n = S::f32s::LEN;
    let len = a.len();
    let end2 = (len / (2 * n)) * (2 * n);
    let end1 = (len / n) * n;

    let mut acc0 = S::f32s::splat(simd, 0.0);
    let mut acc1 = S::f32s::splat(simd, 0.0);
    let mut i = 0;
    while i < end2 {
        let d0 = S::f32s::from_slice(simd, &a[i..i + n]) - S::f32s::from_slice(simd, &b[i..i + n]);
        acc0 = d0.mul_add(d0, acc0);

        let d1 = S::f32s::from_slice(simd, &a[i + n..i + 2 * n])
            - S::f32s::from_slice(simd, &b[i + n..i + 2 * n]);
        acc1 = d1.mul_add(d1, acc1);
        i += 2 * n;
    }
    let mut acc = acc0 + acc1;
    while i < end1 {
        let d = S::f32s::from_slice(simd, &a[i..i + n]) - S::f32s::from_slice(simd, &b[i..i + n]);
        acc = d.mul_add(d, acc);
        i += n;
    }
    let mut sum = hsum_f32s::<S>(acc);
    for j in end1..len {
        let d = a[j] - b[j];
        sum += d * d;
    }
    sum
}

#[cfg(feature = "simd")]
#[inline(always)]
fn matvec_kernel_into<S: Simd>(
    simd: S,
    x: &[f32],
    weight: &[f32],
    bias: &[f32],
    out_dim: usize,
    in_dim: usize,
    out: &mut Vec<f32>,
) {
    out.clear();
    out.reserve(out_dim);
    for (o, &b) in bias.iter().enumerate().take(out_dim) {
        let row = &weight[o * in_dim..(o + 1) * in_dim];
        out.push(b + dot_kernel(simd, x, row));
    }
}

#[cfg(feature = "simd")]
#[inline(always)]
fn zscore_kernel_into<S: Simd>(
    simd: S,
    features: &[f32],
    mean: &[f32],
    std: &[f32],
    eps: f32,
    out: &mut Vec<f32>,
) {
    let len = features.len();
    let n = S::f32s::LEN;
    let end = (len / n) * n;
    let eps_v = S::f32s::splat(simd, eps);
    out.resize(len, 0.0_f32);
    for i in (0..end).step_by(n) {
        let fv = S::f32s::from_slice(simd, &features[i..i + n]);
        let mv = S::f32s::from_slice(simd, &mean[i..i + n]);
        let sv = S::f32s::from_slice(simd, &std[i..i + n]).max(eps_v);
        ((fv - mv) / sv).store_slice(&mut out[i..i + n]);
    }
    for i in end..len {
        out[i] = (features[i] - mean[i]) / std[i].max(eps);
    }
}

#[cfg(feature = "simd")]
#[inline(always)]
fn scale_kernel<S: Simd>(simd: S, v: &mut [f32], scale: f32) {
    let n = S::f32s::LEN;
    let len = v.len();
    let end = (len / n) * n;
    let scale_v = S::f32s::splat(simd, scale);
    for i in (0..end).step_by(n) {
        let x = S::f32s::from_slice(simd, &v[i..i + n]);
        (x * scale_v).store_slice(&mut v[i..i + n]);
    }
    for x in &mut v[end..len] {
        *x *= scale;
    }
}

#[cfg(feature = "simd")]
#[inline(always)]
fn l2_normalize_kernel<S: Simd>(simd: S, v: &mut [f32], eps: f32) {
    let norm = dot_kernel(simd, v, v).sqrt().max(eps);
    scale_kernel(simd, v, 1.0 / norm);
}

#[cfg(feature = "simd")]
#[inline(always)]
fn batch_cosine_dist_kernel<S: Simd>(
    simd: S,
    query: &[f32],
    matrix: &[f32],
    dim: usize,
) -> Vec<f32> {
    let n_items = matrix.len() / dim;
    let mut out = Vec::with_capacity(n_items);
    for i in 0..n_items {
        let row = &matrix[i * dim..(i + 1) * dim];
        let dot = dot_kernel(simd, query, row);
        out.push((1.0_f32 - dot.clamp(-1.0, 1.0)).max(0.0));
    }
    out
}

#[cfg(feature = "simd")]
#[inline(always)]
fn batch_cosine_dist_top_k_kernel<S: Simd>(
    simd: S,
    query: &[f32],
    matrix: &[f32],
    ids: &[u32],
    dim: usize,
    k: usize,
) -> Vec<(u32, f32)> {
    let cap = k.min(ids.len());
    let mut heap = std::collections::BinaryHeap::with_capacity(cap);
    for (i, &id) in ids.iter().enumerate() {
        let row = &matrix[i * dim..(i + 1) * dim];
        let dot = dot_kernel(simd, query, row);
        let dist = (1.0_f32 - dot.clamp(-1.0, 1.0)).max(0.0);
        let entry = CosineHeapEntry { dist, id };
        if heap.len() < cap {
            heap.push(entry);
        } else if let Some(mut top) = heap.peek_mut()
            && entry < *top
        {
            *top = entry;
        }
    }
    heap.into_sorted_vec()
        .into_iter()
        .map(|e| (e.id, e.dist))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fearless_simd_matches_scalar_within_1e5_across_dims() {
        let simd = SimdKernels::new();
        let scalar = SimdKernels::scalar();

        for &dim in &[0usize, 1, 7, 16, 64, 187, 285, 512] {
            let a: Vec<f32> = (0..dim).map(|i| ((i as f32) * 0.17).sin() * 1.5).collect();
            let b: Vec<f32> = (0..dim).map(|i| ((i as f32) * 0.31).cos() * 1.2).collect();
            let m: Vec<f32> = (0..dim).map(|i| ((i as f32) * 0.07).sin() * 0.3).collect();
            let s: Vec<f32> = (0..dim)
                .map(|i| 0.5 + ((i as f32) * 0.11).cos().abs())
                .collect();

            let d_simd = simd.dot_f32(&a, &b);
            let d_sc = scalar.dot_f32(&a, &b);
            assert!(d_simd.is_finite() && d_sc.is_finite());
            assert!(
                (d_simd - d_sc).abs() < 1e-4,
                "dot dim={dim}: simd={d_simd} scalar={d_sc}"
            );

            let l2_simd = simd.l2_distance_sq_f32(&a, &b);
            let l2_sc = scalar.l2_distance_sq_f32(&a, &b);
            assert!(l2_simd.is_finite() && l2_sc.is_finite());
            assert!(
                (l2_simd - l2_sc).abs() < 1e-4,
                "l2_dist_sq dim={dim}: simd={l2_simd} scalar={l2_sc}"
            );

            let z_simd = simd.zscore_f32(&a, &m, &s, 1e-6);
            let z_sc = scalar.zscore_f32(&a, &m, &s, 1e-6);
            assert_eq!(z_simd.len(), z_sc.len());
            for (x, y) in z_simd.iter().zip(z_sc.iter()) {
                assert!(x.is_finite() && y.is_finite());
                assert!((x - y).abs() < 1e-5, "zscore dim={dim}: {x} vs {y}");
            }

            let mut n_simd = a.clone();
            let mut n_sc = a.clone();
            simd.l2_normalize_f32(&mut n_simd, 1e-8);
            scalar.l2_normalize_f32(&mut n_sc, 1e-8);
            assert_eq!(n_simd.len(), n_sc.len());
            for (x, y) in n_simd.iter().zip(n_sc.iter()) {
                assert!(x.is_finite() && y.is_finite());
                assert!((x - y).abs() < 1e-5, "l2_norm dim={dim}: {x} vs {y}");
            }
        }

        // Matvec parity (64 x 285)
        let in_dim = 285;
        let out_dim = 64;
        let x: Vec<f32> = (0..in_dim).map(|i| ((i as f32) * 0.09).sin()).collect();
        let w: Vec<f32> = (0..out_dim * in_dim)
            .map(|i| ((i as f32) * 0.013).cos() * 0.1)
            .collect();
        let bias: Vec<f32> = (0..out_dim).map(|i| (i as f32) * 0.01 - 0.3).collect();
        let y_simd = simd.matvec_f32(&x, &w, &bias, out_dim, in_dim);
        let y_sc = scalar.matvec_f32(&x, &w, &bias, out_dim, in_dim);
        assert_eq!(y_simd.len(), out_dim);
        assert_eq!(y_sc.len(), out_dim);
        assert!(y_simd.iter().all(|v| v.is_finite()));
        assert!(y_sc.iter().all(|v| v.is_finite()));
        let max_diff = y_simd
            .iter()
            .zip(y_sc.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_diff < 1e-5, "matvec max_diff={max_diff}");
    }
}
