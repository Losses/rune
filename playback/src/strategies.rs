use rand::seq::SliceRandom;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AddMode {
    PlayNext,
    AppendToEnd,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UpdateReason {
    AddToPlaylist {
        mode: AddMode,
        index: Option<usize>,
        count: usize,
    },
    RemoveFromPlaylist {
        index: usize,
    },
    ClearPlaylist,
    MovePlaylistItem {
        old_index: usize,
        new_index: usize,
    },
}

pub trait PlaybackStrategy {
    fn next(&self, current_index: usize, playlist_len: usize) -> Option<usize>;
    fn previous(&self, current_index: usize, playlist_len: usize) -> Option<usize>;
    fn on_playlist_end(&self, playlist_len: usize) -> Option<usize>;
    fn get_mapped_track_index(&self, index: usize, playlist_len: usize) -> usize;
    fn get_cursor_for_position(&self, position: usize, playlist_len: usize) -> Option<usize> {
        (0..playlist_len)
            .find(|&cursor| self.get_mapped_track_index(cursor, playlist_len) == position)
    }
    fn on_playlist_updated(&mut self, playlist_len: usize, reason: UpdateReason);
}

pub struct SequentialStrategy;
pub struct RepeatOneStrategy;
pub struct RepeatAllStrategy;
pub struct ShuffleStrategy {
    random_map: Vec<usize>,
    inverse_map: Vec<usize>,
}

/// Generates a random sequence from 0 to max_value, keeping 0 at the first position
///
/// # Parameters
///
/// * `seed` - The seed for the random number generator
/// * `max_value` - The maximum value of the sequence (exclusive)
///
/// # Returns
///
/// Returns a Vec<usize> with a randomized sequence, 0 always at the first position
pub fn get_random_sequence(max_value: usize) -> Vec<usize> {
    let mut result: Vec<usize> = (0..=max_value).collect();
    if max_value > 0 {
        let mut rng = rand::rng();
        result[1..].shuffle(&mut rng);
    }
    result
}

impl PlaybackStrategy for SequentialStrategy {
    fn next(&self, current_index: usize, playlist_len: usize) -> Option<usize> {
        if current_index + 1 < playlist_len {
            Some(current_index + 1)
        } else {
            None
        }
    }

    fn previous(&self, current_index: usize, _playlist_len: usize) -> Option<usize> {
        if current_index > 0 {
            Some(current_index - 1)
        } else {
            None
        }
    }

    fn on_playlist_end(&self, _playlist_len: usize) -> Option<usize> {
        None
    }

    fn get_mapped_track_index(&self, index: usize, _playlist_len: usize) -> usize {
        index
    }

    fn get_cursor_for_position(&self, position: usize, playlist_len: usize) -> Option<usize> {
        (position < playlist_len).then_some(position)
    }

    fn on_playlist_updated(&mut self, _playlist_len: usize, _reason: UpdateReason) {}
}

impl PlaybackStrategy for RepeatOneStrategy {
    fn next(&self, current_index: usize, _playlist_len: usize) -> Option<usize> {
        Some(current_index)
    }

    fn previous(&self, current_index: usize, _playlist_len: usize) -> Option<usize> {
        Some(current_index)
    }

    fn on_playlist_end(&self, _playlist_len: usize) -> Option<usize> {
        None
    }

    fn get_mapped_track_index(&self, index: usize, _playlist_len: usize) -> usize {
        index
    }

    fn get_cursor_for_position(&self, position: usize, playlist_len: usize) -> Option<usize> {
        (position < playlist_len).then_some(position)
    }

    fn on_playlist_updated(&mut self, _playlist_len: usize, _reason: UpdateReason) {}
}

impl PlaybackStrategy for RepeatAllStrategy {
    fn next(&self, current_index: usize, playlist_len: usize) -> Option<usize> {
        if playlist_len == 0 {
            return None;
        }
        Some((current_index + 1) % playlist_len)
    }

    fn previous(&self, current_index: usize, playlist_len: usize) -> Option<usize> {
        if playlist_len == 0 {
            return None;
        }
        Some((current_index + playlist_len - 1) % playlist_len)
    }

    fn on_playlist_end(&self, playlist_len: usize) -> Option<usize> {
        (playlist_len > 0).then_some(0)
    }

    fn get_mapped_track_index(&self, index: usize, _playlist_len: usize) -> usize {
        index
    }

    fn get_cursor_for_position(&self, position: usize, playlist_len: usize) -> Option<usize> {
        (position < playlist_len).then_some(position)
    }

    fn on_playlist_updated(&mut self, _playlist_len: usize, _reason: UpdateReason) {}
}

impl ShuffleStrategy {
    pub fn new(playlist_len: usize) -> Self {
        let mut strategy = ShuffleStrategy {
            random_map: Vec::new(),
            inverse_map: Vec::new(),
        };
        strategy.update_random_map(playlist_len);
        strategy
    }

    fn rebuild_inverse_map(&mut self) {
        self.inverse_map.resize(self.random_map.len(), 0);
        for (cursor, &position) in self.random_map.iter().enumerate() {
            if position < self.inverse_map.len() {
                self.inverse_map[position] = cursor;
            }
        }
    }

    fn update_random_map(&mut self, playlist_len: usize) {
        if playlist_len > 0 {
            self.random_map = get_random_sequence(playlist_len - 1);
        } else {
            self.random_map.clear();
        }
        self.rebuild_inverse_map();
    }

    fn insert_randomized(&mut self, start: usize, count: usize) {
        if count == 0 {
            return;
        }
        let mut to_insert: Vec<usize> = (start..start + count).collect();
        if count > 1 {
            let mut rng = rand::rng();
            to_insert[1..].shuffle(&mut rng);
        }
        self.random_map.splice(start..start, to_insert);
        self.rebuild_inverse_map();
    }
}

impl PlaybackStrategy for ShuffleStrategy {
    fn next(&self, current_index: usize, playlist_len: usize) -> Option<usize> {
        if current_index + 1 < playlist_len {
            Some(current_index + 1)
        } else {
            None
        }
    }

    fn previous(&self, current_index: usize, _playlist_len: usize) -> Option<usize> {
        if current_index > 0 {
            Some(current_index - 1)
        } else {
            None
        }
    }

    fn on_playlist_end(&self, playlist_len: usize) -> Option<usize> {
        (playlist_len > 0).then_some(0)
    }

    fn get_mapped_track_index(&self, index: usize, _playlist_len: usize) -> usize {
        self.random_map[index]
    }

    fn get_cursor_for_position(&self, position: usize, _playlist_len: usize) -> Option<usize> {
        self.inverse_map.get(position).copied()
    }

    fn on_playlist_updated(&mut self, playlist_len: usize, reason: UpdateReason) {
        match reason {
            UpdateReason::AddToPlaylist { mode, index, count } => match mode {
                AddMode::PlayNext => {
                    if let Some(insert_index) = index {
                        // Shift existing indices
                        for i in 0..self.random_map.len() {
                            if self.random_map[i] >= insert_index {
                                self.random_map[i] += count;
                            }
                        }
                        // Insert new randomized tracks
                        self.insert_randomized(insert_index, count);
                    }
                }
                AddMode::AppendToEnd => {
                    let new_tracks_count = playlist_len.saturating_sub(self.random_map.len());
                    self.insert_randomized(self.random_map.len(), new_tracks_count);
                }
            },
            _ => {
                self.update_random_map(playlist_len);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AddMode, PlaybackStrategy, ShuffleStrategy, UpdateReason};

    #[test]
    fn shuffle_play_next_tracks_all_inserted_items() {
        let mut strategy = ShuffleStrategy::new(2);
        strategy.on_playlist_updated(
            5,
            UpdateReason::AddToPlaylist {
                mode: AddMode::PlayNext,
                index: Some(1),
                count: 3,
            },
        );

        let mut mapped = strategy.random_map.clone();
        mapped.sort_unstable();
        assert_eq!(mapped, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn shuffle_zero_count_insert_is_a_no_op() {
        let mut strategy = ShuffleStrategy::new(3);
        let before = strategy.random_map.clone();

        strategy.on_playlist_updated(
            3,
            UpdateReason::AddToPlaylist {
                mode: AddMode::PlayNext,
                index: Some(1),
                count: 0,
            },
        );
        assert_eq!(strategy.random_map, before);

        strategy.on_playlist_updated(
            3,
            UpdateReason::AddToPlaylist {
                mode: AddMode::AppendToEnd,
                index: None,
                count: 0,
            },
        );
        assert_eq!(strategy.random_map, before);
    }

    #[test]
    fn shuffle_inverse_lookup_matches_random_map_across_mutations() {
        let assert_inverse_consistent = |strategy: &ShuffleStrategy, len: usize| {
            assert_eq!(strategy.random_map.len(), len);
            assert_eq!(strategy.inverse_map.len(), len);
            for position in 0..len {
                let cursor = strategy
                    .get_cursor_for_position(position, len)
                    .expect("position in range must resolve to a cursor");
                assert_eq!(strategy.get_mapped_track_index(cursor, len), position);
            }
            assert_eq!(strategy.get_cursor_for_position(len, len), None);
        };

        let mut strategy = ShuffleStrategy::new(6);
        assert_inverse_consistent(&strategy, 6);

        strategy.on_playlist_updated(
            9,
            UpdateReason::AddToPlaylist {
                mode: AddMode::PlayNext,
                index: Some(2),
                count: 3,
            },
        );
        assert_inverse_consistent(&strategy, 9);

        strategy.on_playlist_updated(
            12,
            UpdateReason::AddToPlaylist {
                mode: AddMode::AppendToEnd,
                index: None,
                count: 3,
            },
        );
        assert_inverse_consistent(&strategy, 12);

        strategy.on_playlist_updated(11, UpdateReason::RemoveFromPlaylist { index: 4 });
        assert_inverse_consistent(&strategy, 11);

        strategy.on_playlist_updated(0, UpdateReason::ClearPlaylist);
        assert_inverse_consistent(&strategy, 0);
    }

    #[test]
    fn empty_playlist_strategies_return_none_without_panicking() {
        use super::RepeatAllStrategy;

        let repeat_all = RepeatAllStrategy;
        assert_eq!(repeat_all.next(0, 0), None);
        assert_eq!(repeat_all.previous(0, 0), None);
        assert_eq!(repeat_all.on_playlist_end(0), None);

        let shuffle = ShuffleStrategy::new(0);
        assert_eq!(shuffle.on_playlist_end(0), None);
    }
}
