//! Group tracks whose fingerprints match without matching every pair.
//!
//! Three filters keep the work proportional to the number of duplicates instead of the number of
//! pairs:
//! - identical fingerprints are matched once, through one representative;
//! - a pair whose fingerprint lengths cannot reach the threshold is skipped, which never changes
//!   a result;
//! - only pairs that share enough fingerprint values are matched. An inverted index from values
//!   to fingerprints finds them, the way AcoustID selects candidates before it compares
//!   fingerprints in full.

use std::collections::HashMap;

use anyhow::Result;
use rayon::prelude::*;
use tag_editor::music_brainz::fingerprint::{
    Configuration, calculate_similarity_score, get_track_duration_in_secs, match_fingerprints,
};

/// A value found in more distinct fingerprints than this is ignored when selecting candidates.
/// Such values (silence, shared intros) would otherwise pair every fingerprint that contains them.
const MAX_FINGERPRINTS_PER_VALUE: usize = 100;

/// The index is built in `1 << INDEX_PASS_BITS` passes over disjoint shares of the values, so
/// only one share is held in memory at a time.
const INDEX_PASS_BITS: u32 = 4;

/// Relative slack on the length bound, so that f32 rounding in a score can never make a skipped
/// pair qualify.
const LENGTH_RATIO_SLACK: f64 = 1e-3;

/// Candidates matched between two progress reports and cancellation checks.
const MATCH_CHUNK: usize = 1024;

/// The similarity of two fingerprints, scored against the longer one.
pub(super) fn similarity(first: &[u32], second: &[u32], config: &Configuration) -> Result<f32> {
    let segments = match_fingerprints(first, second, config)?;
    let duration =
        get_track_duration_in_secs(first, config).max(get_track_duration_in_secs(second, config));
    Ok(calculate_similarity_score(&segments, duration, config))
}

/// Groups of indices into `fingerprints` whose fingerprints score at least `threshold`, directly
/// or through other members of the group. Groups and their members are in ascending order.
///
/// A threshold at or below 0 puts every fingerprint into one group. Above 0, pairs that share
/// fewer fingerprint values than the minimum are never matched. Returns `None` when cancelled.
pub(super) fn duplicate_groups(
    fingerprints: &[Vec<u32>],
    threshold: f32,
    config: &Configuration,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(usize, usize),
) -> Result<Option<Vec<Vec<usize>>>> {
    if cancelled() {
        return Ok(None);
    }
    if threshold <= 0.0 {
        let all: Vec<usize> = (0..fingerprints.len()).collect();
        return Ok(Some(if all.len() > 1 { vec![all] } else { Vec::new() }));
    }
    let mut copies: HashMap<&[u32], Vec<usize>> = HashMap::new();
    for (index, fingerprint) in fingerprints.iter().enumerate() {
        copies.entry(fingerprint).or_default().push(index);
    }
    let mut copies: Vec<Vec<usize>> = copies.into_values().collect();
    copies.sort_unstable();
    let distinct: Vec<&[u32]> = copies
        .iter()
        .map(|indices| fingerprints[indices[0]].as_slice())
        .collect();

    let mut groups = Groups::new(fingerprints.len());
    for (indices, fingerprint) in copies.iter().zip(&distinct) {
        if indices.len() < 2 {
            continue;
        }
        if cancelled() {
            return Ok(None);
        }
        if similarity(fingerprint, fingerprint, config)? >= threshold {
            for &index in &indices[1..] {
                groups.join(indices[0], index);
            }
        }
    }
    let Some(candidates) = candidate_pairs(&distinct, threshold, cancelled) else {
        return Ok(None);
    };
    let mut done = 0;
    for chunk in candidates.chunks(MATCH_CHUNK) {
        if cancelled() {
            return Ok(None);
        }
        let scores = chunk
            .par_iter()
            .map(|&(first, second)| {
                similarity(distinct[first as usize], distinct[second as usize], config)
            })
            .collect::<Result<Vec<f32>>>()?;
        for (&(first, second), score) in chunk.iter().zip(scores) {
            if score >= threshold {
                groups.join(copies[first as usize][0], copies[second as usize][0]);
            }
        }
        done += chunk.len();
        progress(done, candidates.len());
    }
    if cancelled() {
        return Ok(None);
    }
    Ok(Some(groups.into_groups()))
}

/// Whether two fingerprints of these lengths can score at least `threshold`.
///
/// The matcher scores segments at one alignment inside the overlap, so their total length is at
/// most the shorter fingerprint, each segment is weighted at most 1, and the score divides by the
/// longer fingerprint. A score therefore never exceeds the ratio of the two lengths.
fn lengths_can_reach(first: usize, second: usize, threshold: f32) -> bool {
    let (short, long) = (first.min(second) as f64, first.max(second) as f64);
    short >= f64::from(threshold) * long * (1.0 - LENGTH_RATIO_SLACK)
}

/// The fewest shared fingerprint values for a pair to be matched at `threshold`.
///
/// Measured on a real library: the weakest pair at or above 0.85 shared 41 values, and the
/// weakest pair at or above 0.65 shared 3.
fn min_shared_values(threshold: f32) -> u32 {
    if threshold >= 0.85 { 3 } else { 2 }
}

fn index_pass(value: u32) -> u32 {
    value.wrapping_mul(0x9E37_79B9) >> (32 - INDEX_PASS_BITS)
}

/// Index pairs `(i, j)` with `i < j` whose lengths can reach `threshold` and that share at least
/// the minimum number of values, counting a repeated value as often as both contain it. Returns
/// `None` when cancelled.
fn candidate_pairs(
    fingerprints: &[&[u32]],
    threshold: f32,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<(u32, u32)>> {
    let mut shared: HashMap<(u32, u32), u32> = HashMap::new();
    let mut values = Vec::new();
    // (value, fingerprint index, occurrences in that fingerprint)
    let mut entries: Vec<(u32, u32, u32)> = Vec::new();
    for pass in 0..1 << INDEX_PASS_BITS {
        if cancelled() {
            return None;
        }
        entries.clear();
        for (index, fingerprint) in fingerprints.iter().enumerate() {
            values.clear();
            values.extend(
                fingerprint
                    .iter()
                    .copied()
                    .filter(|&value| index_pass(value) == pass),
            );
            values.sort_unstable();
            for run in values.chunk_by(|a, b| a == b) {
                entries.push((run[0], index as u32, run.len() as u32));
            }
        }
        entries.sort_unstable();
        for run in entries.chunk_by(|a, b| a.0 == b.0) {
            if run.len() > MAX_FINGERPRINTS_PER_VALUE {
                continue;
            }
            for (position, &(_, first, first_count)) in run.iter().enumerate() {
                for &(_, second, second_count) in &run[position + 1..] {
                    if lengths_can_reach(
                        fingerprints[first as usize].len(),
                        fingerprints[second as usize].len(),
                        threshold,
                    ) {
                        *shared.entry((first, second)).or_default() +=
                            first_count.min(second_count);
                    }
                }
            }
        }
    }
    let minimum = min_shared_values(threshold);
    let mut pairs: Vec<(u32, u32)> = shared
        .into_iter()
        .filter(|&(_, count)| count >= minimum)
        .map(|(pair, _)| pair)
        .collect();
    pairs.sort_unstable();
    Some(pairs)
}

/// Disjoint sets of fingerprint indices.
struct Groups {
    parent: Vec<usize>,
}

impl Groups {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
        }
    }

    fn root(&mut self, mut index: usize) -> usize {
        while self.parent[index] != index {
            self.parent[index] = self.parent[self.parent[index]];
            index = self.parent[index];
        }
        index
    }

    fn join(&mut self, first: usize, second: usize) {
        let (first, second) = (self.root(first), self.root(second));
        if first != second {
            self.parent[first.max(second)] = first.min(second);
        }
    }

    /// The sets with more than one member.
    fn into_groups(mut self) -> Vec<Vec<usize>> {
        let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
        for index in 0..self.parent.len() {
            let root = self.root(index);
            groups.entry(root).or_default().push(index);
        }
        let mut groups: Vec<Vec<usize>> = groups
            .into_values()
            .filter(|group| group.len() > 1)
            .collect();
        groups.sort_unstable();
        groups
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::fingerprints::{fingerprint, noisy_copy};

    fn all_pairs_groups(fingerprints: &[Vec<u32>], threshold: f32) -> Vec<Vec<usize>> {
        let config = Configuration::default();
        let mut groups = Groups::new(fingerprints.len());
        for first in 0..fingerprints.len() {
            for second in first + 1..fingerprints.len() {
                if similarity(&fingerprints[first], &fingerprints[second], &config).unwrap()
                    >= threshold
                {
                    groups.join(first, second);
                }
            }
        }
        groups.into_groups()
    }

    fn groups_at(fingerprints: &[Vec<u32>], threshold: f32) -> Vec<Vec<usize>> {
        duplicate_groups(
            fingerprints,
            threshold,
            &Configuration::default(),
            &|| false,
            &|_, _| {},
        )
        .unwrap()
        .unwrap()
    }

    /// Originals next to exact copies, re-encodes with different amounts of noise, and shortened
    /// versions, including one whose length ratio is exactly 0.85.
    fn library() -> Vec<Vec<u32>> {
        let mut library = Vec::new();
        for seed in 0..30u64 {
            let original = fingerprint(seed, 200 + 20 * (seed as usize % 7));
            let variant = match seed % 6 {
                0 => original.clone(),
                1 => noisy_copy(&original, 2, 4),
                2 => noisy_copy(&original, 3, 8),
                3 => noisy_copy(&original, 2, 12),
                4 => original[..original.len() * 85 / 100].to_vec(),
                _ => original[original.len() * 3 / 10..].to_vec(),
            };
            library.push(original);
            library.push(variant);
        }
        library.push(library[0].clone());
        library
    }

    #[test]
    fn candidate_selection_finds_the_groups_of_an_all_pairs_comparison() {
        let library = library();
        let mut previous: Option<Vec<Vec<usize>>> = None;
        for threshold in [0.65, 0.75, 0.85, 0.95] {
            let expected = all_pairs_groups(&library, threshold);
            assert!(!expected.is_empty(), "no duplicates at {threshold}");
            assert_ne!(
                previous.as_ref(),
                Some(&expected),
                "same groups at {threshold}"
            );
            assert_eq!(groups_at(&library, threshold), expected, "at {threshold}");
            previous = Some(expected);
        }
    }

    #[test]
    fn the_length_bound_keeps_pairs_that_can_reach_the_threshold() {
        assert!(lengths_can_reach(85, 100, 0.85));
        assert!(lengths_can_reach(100, 85, 0.85));
        assert!(!lengths_can_reach(84, 100, 0.85));
    }

    #[test]
    fn a_threshold_at_or_below_zero_groups_every_fingerprint() {
        let library = vec![fingerprint(1, 50), fingerprint(2, 80), Vec::new()];
        assert_eq!(groups_at(&library, 0.0), vec![vec![0, 1, 2]]);
        assert!(groups_at(&library[..1], 0.0).is_empty());
    }

    #[test]
    fn cancellation_returns_no_groups() {
        for threshold in [0.0, 0.85] {
            let found = duplicate_groups(
                &library(),
                threshold,
                &Configuration::default(),
                &|| true,
                &|_, _| {},
            )
            .unwrap();
            assert!(found.is_none(), "at {threshold}");
        }
    }
}
