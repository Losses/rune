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
//!
//! Shared values are counted for one fingerprint at a time, and its candidates are matched right
//! away, so memory grows with the number of fingerprint values rather than with the number of
//! pairs that share one.

use anyhow::Result;
use rayon::prelude::*;
use std::collections::HashMap;
use tag_editor::music_brainz::fingerprint::{
    Configuration, calculate_similarity_score, get_track_duration_in_secs, match_fingerprints,
};

/// The most fingerprints that count one value as shared with each other. A value found in more
/// fingerprints (silence, shared intros) is split into groups of at most this many, in an order
/// that differs from value to value, so that it never pairs every fingerprint that contains it
/// and near-identical fingerprints still share it in most of their values.
const MAX_FINGERPRINTS_PER_VALUE: usize = 100;

/// The index is built in `1 << INDEX_PASS_BITS` passes over disjoint shares of the values, so
/// only one share is sorted at a time.
const INDEX_PASS_BITS: u32 = 4;

/// Relative slack on the length bound, so that f32 rounding in a score can never make a skipped
/// pair qualify.
const LENGTH_RATIO_SLACK: f64 = 1e-3;

/// Fingerprints whose candidates are matched between two progress reports and cancellation
/// checks.
const MATCH_CHUNK: usize = 256;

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
/// fewer fingerprint values than the minimum are never matched. Progress counts distinct
/// fingerprints whose candidates were matched. Returns `None` when cancelled.
pub(super) fn duplicate_groups(
    fingerprints: &[Vec<u32>],
    threshold: f32,
    config: &Configuration,
    cancelled: &(dyn Fn() -> bool + Sync),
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
    let Some(index) = SharedValues::new(&distinct, cancelled) else {
        return Ok(None);
    };
    let minimum = min_shared_values(threshold);
    let indices: Vec<usize> = (0..distinct.len()).collect();
    let mut done = 0;
    for chunk in indices.chunks(MATCH_CHUNK) {
        if cancelled() {
            return Ok(None);
        }
        use crate::actions::utils::background_compute_pool;
        let matches = background_compute_pool().install(|| {
            chunk
                .par_iter()
                .map_init(
                    || Counts::new(distinct.len()),
                    |counts, &first| -> Result<Vec<(usize, usize)>> {
                        let mut matches = Vec::new();
                        // After a cancellation the remaining work of the chunk is skipped, and the
                        // chunk then reports it.
                        let Some(candidates) = index
                            .candidates(first, &distinct, threshold, minimum, counts, cancelled)
                        else {
                            return Ok(matches);
                        };
                        for second in candidates {
                            if cancelled() {
                                break;
                            }
                            if similarity(distinct[first], distinct[second], config)? >= threshold {
                                matches.push((first, second));
                            }
                        }
                        Ok(matches)
                    },
                )
                .collect::<Result<Vec<_>>>()
        })?;
        for (first, second) in matches.into_iter().flatten() {
            groups.join(copies[first][0], copies[second][0]);
        }
        done += chunk.len();
        progress(done, distinct.len());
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

/// A pseudo-random order of the fingerprints that contain `value`, different for every value.
fn value_order(value: u32, index: u32) -> u64 {
    let mut mixed =
        ((u64::from(value) << 32) | u64::from(index)).wrapping_add(0x9E37_79B9_7F4A_7C15);
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    mixed ^ (mixed >> 31)
}

/// For every value found in more than one fingerprint, the groups of fingerprints that count it
/// as shared.
struct SharedValues {
    /// `(fingerprint, occurrences in it)` of every group, group after group, each group in
    /// ascending fingerprint order.
    members: Vec<(u32, u32)>,
    /// Where each group starts in `members`, followed by the end of the last group.
    group_starts: Vec<usize>,
    /// `(group, occurrences)` of every fingerprint, fingerprint after fingerprint.
    memberships: Vec<(u32, u32)>,
    /// Where each fingerprint starts in `memberships`, followed by the end of the last one.
    membership_starts: Vec<usize>,
}

impl SharedValues {
    /// Returns `None` when cancelled.
    fn new(fingerprints: &[&[u32]], cancelled: &dyn Fn() -> bool) -> Option<Self> {
        let mut members: Vec<(u32, u32)> = Vec::new();
        let mut group_starts = vec![0];
        let mut values = Vec::new();
        // (value, fingerprint, occurrences in that fingerprint)
        let mut entries: Vec<(u32, u32, u32)> = Vec::new();
        let mut order: Vec<(u64, u32, u32)> = Vec::new();
        let mut group: Vec<(u32, u32)> = Vec::new();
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
                if run.len() < 2 {
                    continue;
                }
                if run.len() <= MAX_FINGERPRINTS_PER_VALUE {
                    members.extend(run.iter().map(|&(_, index, count)| (index, count)));
                    group_starts.push(members.len());
                    continue;
                }
                order.clear();
                order.extend(
                    run.iter()
                        .map(|&(value, index, count)| (value_order(value, index), index, count)),
                );
                order.sort_unstable();
                let parts = run.len().div_ceil(MAX_FINGERPRINTS_PER_VALUE);
                for part in 0..parts {
                    group.clear();
                    group.extend(
                        order[part * run.len() / parts..(part + 1) * run.len() / parts]
                            .iter()
                            .map(|&(_, index, count)| (index, count)),
                    );
                    if group.len() > 1 {
                        group.sort_unstable();
                        members.extend_from_slice(&group);
                        group_starts.push(members.len());
                    }
                }
            }
        }
        let mut membership_starts = vec![0; fingerprints.len() + 1];
        for &(index, _) in &members {
            membership_starts[index as usize + 1] += 1;
        }
        for index in 0..fingerprints.len() {
            membership_starts[index + 1] += membership_starts[index];
        }
        let mut filled = membership_starts.clone();
        let mut memberships = vec![(0, 0); members.len()];
        for (group, bounds) in group_starts.windows(2).enumerate() {
            for &(index, count) in &members[bounds[0]..bounds[1]] {
                memberships[filled[index as usize]] = (group as u32, count);
                filled[index as usize] += 1;
            }
        }
        Some(Self {
            members,
            group_starts,
            memberships,
            membership_starts,
        })
    }

    /// The fingerprints after `first` whose lengths can reach `threshold` and that share at least
    /// `minimum` values with it, counting a repeated value as often as both contain it. Returns
    /// `None` when cancelled.
    fn candidates(
        &self,
        first: usize,
        fingerprints: &[&[u32]],
        threshold: f32,
        minimum: u32,
        counts: &mut Counts,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Vec<usize>> {
        let length = fingerprints[first].len();
        let memberships =
            &self.memberships[self.membership_starts[first]..self.membership_starts[first + 1]];
        for &(group, first_count) in memberships {
            if cancelled() {
                counts.clear();
                return None;
            }
            let group = group as usize;
            let members = &self.members[self.group_starts[group]..self.group_starts[group + 1]];
            let after = members.partition_point(|&(second, _)| second as usize <= first);
            for &(second, second_count) in &members[after..] {
                let second = second as usize;
                if lengths_can_reach(length, fingerprints[second].len(), threshold) {
                    counts.add(second, first_count.min(second_count));
                }
            }
        }
        Some(counts.drain_at_least(minimum))
    }
}

/// Shared-value counts against one fingerprint, reset after each.
struct Counts {
    shared: Vec<u32>,
    touched: Vec<usize>,
}

impl Counts {
    fn new(len: usize) -> Self {
        Self {
            shared: vec![0; len],
            touched: Vec::new(),
        }
    }

    fn add(&mut self, index: usize, count: u32) {
        if self.shared[index] == 0 {
            self.touched.push(index);
        }
        self.shared[index] += count;
    }

    /// The indices counted at least `minimum`, in ascending order, resetting every count.
    fn drain_at_least(&mut self, minimum: u32) -> Vec<usize> {
        let mut found: Vec<usize> = self
            .touched
            .iter()
            .copied()
            .filter(|&index| self.shared[index] >= minimum)
            .collect();
        self.clear();
        found.sort_unstable();
        found
    }

    /// Resets every count.
    fn clear(&mut self) {
        for &index in &self.touched {
            self.shared[index] = 0;
        }
        self.touched.clear();
    }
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
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    /// Fingerprints that differ from each other only in their last item, so each value they share
    /// is in all of them.
    fn near_copies(count: usize) -> Vec<Vec<u32>> {
        let original = fingerprint(7, 64);
        (1..=count as u32)
            .map(|variant| {
                let mut copy = original.clone();
                copy[63] ^= variant;
                copy
            })
            .collect()
    }

    #[test]
    fn values_in_more_fingerprints_than_one_group_still_match_them() {
        for count in [
            MAX_FINGERPRINTS_PER_VALUE / 2,
            MAX_FINGERPRINTS_PER_VALUE * 3 / 2,
        ] {
            let library = near_copies(count);
            let expected = all_pairs_groups(&library, 0.95);
            assert_eq!(
                expected,
                vec![(0..count).collect::<Vec<_>>()],
                "{count} copies"
            );
            assert_eq!(groups_at(&library, 0.95), expected, "{count} copies");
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

    #[test]
    fn cancellation_during_matching_returns_no_groups() {
        let library = library();
        for checks in [2, 10, 100, 1_000] {
            let done = AtomicUsize::new(0);
            let found = duplicate_groups(
                &library,
                0.85,
                &Configuration::default(),
                &|| done.fetch_add(1, Ordering::Relaxed) >= checks,
                &|_, _| {},
            )
            .unwrap();
            assert!(found.is_none(), "after {checks} checks");
        }
    }
}
