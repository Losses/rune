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
    fn on_playlist_updated(&mut self, playlist_len: usize, reason: UpdateReason);
}

pub struct SequentialStrategy;
pub struct RepeatOneStrategy;
pub struct RepeatAllStrategy;
pub struct ShuffleStrategy {
    random_map: Vec<usize>,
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

    fn on_playlist_updated(&mut self, _playlist_len: usize, _reason: UpdateReason) {}
}

impl PlaybackStrategy for RepeatAllStrategy {
    fn next(&self, current_index: usize, playlist_len: usize) -> Option<usize> {
        Some((current_index + 1) % playlist_len)
    }

    fn previous(&self, current_index: usize, playlist_len: usize) -> Option<usize> {
        Some((current_index + playlist_len - 1) % playlist_len)
    }

    fn on_playlist_end(&self, _playlist_len: usize) -> Option<usize> {
        Some(0)
    }

    fn get_mapped_track_index(&self, index: usize, _playlist_len: usize) -> usize {
        index
    }

    fn on_playlist_updated(&mut self, _playlist_len: usize, _reason: UpdateReason) {}
}

impl ShuffleStrategy {
    pub fn new(playlist_len: usize) -> Self {
        let mut strategy = ShuffleStrategy {
            random_map: Vec::new(),
        };
        strategy.update_random_map(playlist_len);
        strategy
    }

    fn update_random_map(&mut self, playlist_len: usize) {
        if playlist_len > 0 {
            self.random_map = get_random_sequence(playlist_len - 1);
        } else {
            self.random_map.clear();
        }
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

    fn on_playlist_end(&self, _playlist_len: usize) -> Option<usize> {
        Some(0)
    }

    fn get_mapped_track_index(&self, index: usize, _playlist_len: usize) -> usize {
        self.random_map[index]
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
                if playlist_len > 0 {
                    self.random_map = get_random_sequence(playlist_len - 1);
                } else {
                    self.random_map.clear();
                }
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
}
