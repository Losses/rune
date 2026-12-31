use std::{
    collections::HashSet,
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result};
use playback::{
    PlaybackMode,
    player::{
        HandoffBlockId, InterruptedItem, OnlineInLibraryFile, PlayerStatus, PlayingItem, QueueEntry,
    },
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::messages::PlaybackMode as WirePlaybackMode;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum StoredItem {
    LibraryTrack {
        library_id: Uuid,
        track: String,
    },
    IndependentFile {
        path: String,
    },
    Online {
        url: String,
        library: Option<(String, String, i32)>,
    },
    Unknown,
}
impl From<PlayingItem> for StoredItem {
    fn from(item: PlayingItem) -> Self {
        match item {
            PlayingItem::LibraryTrack { library_id, track } => {
                Self::LibraryTrack { library_id, track }
            }
            PlayingItem::IndependentFile(path) => Self::IndependentFile { path },
            PlayingItem::Online(url, library) => Self::Online {
                url,
                library: library.map(|f| (f.host, f.fingerprint, f.id)),
            },
            PlayingItem::Unknown => Self::Unknown,
        }
    }
}
impl From<StoredItem> for PlayingItem {
    fn from(item: StoredItem) -> Self {
        match item {
            StoredItem::LibraryTrack { library_id, track } => {
                Self::LibraryTrack { library_id, track }
            }
            StoredItem::IndependentFile { path } => Self::IndependentFile(path),
            StoredItem::Online { url, library } => Self::Online(
                url,
                library.map(|(host, fingerprint, id)| OnlineInLibraryFile {
                    host,
                    fingerprint,
                    id,
                }),
            ),
            StoredItem::Unknown => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct StoredPlaybackOrigin {
    context: String,
    entity_uuid: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct StoredQueueEntry {
    item: StoredItem,
    block: Option<Uuid>,
    #[serde(default)]
    origin: Option<StoredPlaybackOrigin>,
}

impl StoredItem {
    fn matches_item(&self, item: &PlayingItem) -> bool {
        match (self, item) {
            (
                Self::LibraryTrack {
                    library_id: a_lib,
                    track: a_track,
                },
                PlayingItem::LibraryTrack {
                    library_id: b_lib,
                    track: b_track,
                },
            ) => a_lib == b_lib && a_track == b_track,
            (Self::IndependentFile { path: a }, PlayingItem::IndependentFile(b)) => a == b,
            (
                Self::Online {
                    url: a_url,
                    library: a_lib,
                },
                PlayingItem::Online(b_url, b_lib),
            ) => {
                a_url == b_url
                    && match (a_lib.as_ref(), b_lib.as_ref()) {
                        (None, None) => true,
                        (Some((a_host, a_fp, a_id)), Some(b)) => {
                            a_host == &b.host && a_fp == &b.fingerprint && a_id == &b.id
                        }
                        _ => false,
                    }
            }
            (Self::Unknown, PlayingItem::Unknown) => true,
            _ => false,
        }
    }
}

impl StoredQueueEntry {
    fn matches_entry(&self, entry: &QueueEntry) -> bool {
        self.block == entry.block.map(|b| b.0)
            && self.item.matches_item(&entry.item)
            && match (self.origin.as_ref(), entry.origin.as_ref()) {
                (None, None) => true,
                (Some(a), Some(b)) => a.context == b.context && a.entity_uuid == b.entity_uuid,
                _ => false,
            }
    }
}

impl From<QueueEntry> for StoredQueueEntry {
    fn from(entry: QueueEntry) -> Self {
        Self {
            item: entry.item.into(),
            block: entry.block.map(|block| block.0),
            origin: entry.origin.map(|origin| StoredPlaybackOrigin {
                context: origin.context,
                entity_uuid: origin.entity_uuid,
            }),
        }
    }
}

impl From<&StoredQueueEntry> for QueueEntry {
    fn from(entry: &StoredQueueEntry) -> Self {
        Self {
            item: entry.item.clone().into(),
            block: entry.block.map(HandoffBlockId),
            origin: entry
                .origin
                .as_ref()
                .map(|origin| playback::player::PlaybackOrigin {
                    context: origin.context.clone(),
                    entity_uuid: origin.entity_uuid.clone(),
                }),
        }
    }
}

/// The controller device whose load started the playback the queue continues. It persists
/// with the queue because the playback it names does: a restart that resumes the queue resumes
/// that controller's playback, so a revocation still reaches it. Resuming or pausing does not
/// change it; the next started load does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredPlaybackOwner {
    pub fingerprint: String,
    pub public_key: String,
}

const CURSOR_VERSION: u32 = 1;

pub(crate) fn cursor_path(path: &Path) -> PathBuf {
    path.with_extension("cursor.json")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionCursor {
    version: u32,
    pub session_id: Uuid,
    pub queue_revision: u64,
    pub cursor_epoch: u64,
    pub index: Option<usize>,
    pub position: Duration,
    pub mode: WirePlaybackMode,
}

impl SessionCursor {
    pub fn write(&self, session_path: &Path) -> Result<()> {
        let dir = session_path
            .parent()
            .context("Session store has no directory")?;
        fs::create_dir_all(dir).context("Create session directory")?;
        let target = cursor_path(session_path);
        let temporary = session_path.with_extension("cursor.json.tmp");
        let file = File::create(&temporary).context("Create temporary session cursor")?;
        let mut writer = std::io::BufWriter::new(file);
        serde_json::to_writer(&mut writer, self).context("Write session cursor")?;
        writer.flush().context("Flush session cursor")?;
        fs::rename(&temporary, &target).context("Publish session cursor")?;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SessionState {
    version: u32,
    pub session_id: Uuid,
    pub queue_revision: u64,
    #[serde(default)]
    pub cursor_epoch: u64,
    queue: Vec<StoredQueueEntry>,
    pub handoff_blocks: Vec<HandoffBlock>,
    pub index: Option<usize>,
    pub position: Duration,
    pub mode: WirePlaybackMode,
    #[serde(default)]
    pub playback_owner: Option<StoredPlaybackOwner>,
    /// Stamps the load that recorded `playback_owner`, so an interrupted load can hand the
    /// ownership back only while nothing newer has taken it. It lives in memory only: after a
    /// restart no interrupted load survives to roll anything back.
    #[serde(skip)]
    pub playback_owner_generation: u64,
    /// Monotonic counter bumped on structural mutations (queue, revision, handoff blocks, owner).
    #[serde(skip)]
    pub structure_gen: u64,
    /// Monotonic counter bumped on cursor mutations (index, position, mode).
    #[serde(skip)]
    pub cursor_gen: u64,
}

impl PartialEq for SessionState {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.session_id == other.session_id
            && self.queue_revision == other.queue_revision
            && self.cursor_epoch == other.cursor_epoch
            && self.queue == other.queue
            && self.handoff_blocks == other.handoff_blocks
            && self.index == other.index
            && self.position == other.position
            && self.mode == other.mode
            && self.playback_owner == other.playback_owner
            && self.playback_owner_generation == other.playback_owner_generation
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct HandoffBlock {
    pub id: Uuid,
    pub interrupted: StoredInterruptedItem,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum StoredInterruptedItem {
    Nothing {
        // A record written before the mode was captured has none; it restores nothing then.
        #[serde(default)]
        playback_mode: Option<WirePlaybackMode>,
    },
    Item {
        index_hint: usize,
        item: StoredItem,
        position: Duration,
        #[serde(default)]
        playback_mode: Option<WirePlaybackMode>,
        #[serde(default)]
        playing: bool,
    },
}

impl From<InterruptedItem> for StoredInterruptedItem {
    fn from(value: InterruptedItem) -> Self {
        match value {
            InterruptedItem::Nothing { playback_mode } => Self::Nothing {
                playback_mode: playback_mode.map(Into::into),
            },
            InterruptedItem::Item {
                index_hint,
                item,
                position,
                playback_mode,
                playing,
            } => Self::Item {
                index_hint,
                item: item.into(),
                position,
                playback_mode: playback_mode.map(Into::into),
                playing,
            },
        }
    }
}

impl From<StoredInterruptedItem> for InterruptedItem {
    fn from(value: StoredInterruptedItem) -> Self {
        match value {
            StoredInterruptedItem::Nothing { playback_mode } => Self::Nothing {
                playback_mode: playback_mode.map(Into::into),
            },
            StoredInterruptedItem::Item {
                index_hint,
                item,
                position,
                playback_mode,
                playing,
            } => Self::Item {
                index_hint,
                item: item.into(),
                position,
                playback_mode: playback_mode.map(Into::into),
                playing,
            },
        }
    }
}
impl Default for SessionState {
    fn default() -> Self {
        Self {
            version: 6,
            session_id: Uuid::new_v4(),
            queue_revision: 0,
            cursor_epoch: 0,
            queue: Vec::new(),
            handoff_blocks: Vec::new(),
            index: None,
            position: Duration::ZERO,
            mode: WirePlaybackMode::Sequential,
            playback_owner: None,
            playback_owner_generation: 0,
            structure_gen: 0,
            cursor_gen: 0,
        }
    }
}
impl SessionState {
    pub fn bump_structure_gen(&mut self) {
        self.structure_gen = self.structure_gen.wrapping_add(1);
    }

    pub fn set_queue_revision(&mut self, revision: u64) {
        if self.queue_revision != revision {
            self.queue_revision = revision;
            self.bump_structure_gen();
        }
    }

    pub fn set_playback_owner(&mut self, owner: Option<StoredPlaybackOwner>) {
        if self.playback_owner != owner {
            self.playback_owner = owner;
            self.bump_structure_gen();
        }
    }

    pub fn add_handoff_block(
        &mut self,
        id: HandoffBlockId,
        interrupted: InterruptedItem,
        source: Option<String>,
    ) {
        self.handoff_blocks.push(HandoffBlock {
            id: id.0,
            interrupted: interrupted.into(),
            source,
        });
        self.bump_structure_gen();
    }

    pub fn handoff_blocks_from_source(&self, source: &str) -> Vec<HandoffBlock> {
        self.handoff_blocks
            .iter()
            .filter(|block| block.source.as_deref() == Some(source))
            .cloned()
            .collect()
    }

    pub fn handoff_block(&self, id: HandoffBlockId) -> Option<HandoffBlock> {
        self.handoff_blocks
            .iter()
            .find(|block| block.id == id.0)
            .cloned()
    }

    pub fn remove_handoff_block(&mut self, id: HandoffBlockId) {
        let before = self.handoff_blocks.len();
        self.handoff_blocks.retain(|block| block.id != id.0);
        if self.handoff_blocks.len() != before {
            self.bump_structure_gen();
        }
    }

    pub fn clear_handoff_blocks(&mut self) {
        if !self.handoff_blocks.is_empty() {
            self.handoff_blocks.clear();
            self.bump_structure_gen();
        }
    }

    pub fn read(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => {
                let value: serde_json::Value =
                    serde_json::from_slice(&bytes).context("Read player session")?;
                let version = value
                    .get("version")
                    .and_then(Value::as_u64)
                    .unwrap_or_default();
                if version == 6 {
                    let mut state: Self =
                        serde_json::from_value(value).context("Read player session v6")?;
                    if state.index.is_some_and(|i| i >= state.queue.len()) {
                        state.index = None;
                        state.position = Duration::ZERO;
                    }
                    if let Ok(cursor_bytes) = fs::read(cursor_path(path))
                        && let Ok(cursor) = serde_json::from_slice::<SessionCursor>(&cursor_bytes)
                        && cursor.version == CURSOR_VERSION
                        && cursor.session_id == state.session_id
                        && cursor.queue_revision == state.queue_revision
                        && cursor.cursor_epoch == state.cursor_epoch
                        && cursor.index.is_none_or(|i| i < state.queue.len())
                    {
                        state.index = cursor.index;
                        state.position = cursor.position;
                        state.mode = cursor.mode;
                    }
                    return Ok(state);
                }
                log::info!(
                    "Player session store has unsupported version {version}; starting empty"
                );
                let state = Self::default();
                state.write(path)?;
                Ok(state)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let state = Self::default();
                state.write(path)?;
                Ok(state)
            }
            Err(error) => Err(error).context("Read player session store"),
        }
    }
    pub fn update(&mut self, status: &PlayerStatus) {
        self.update_cursor(status);
        self.update_queue(&status.playlist);
    }
    pub fn update_queue(&mut self, entries: &[QueueEntry]) {
        let queue_changed = self.queue.len() != entries.len()
            || self
                .queue
                .iter()
                .zip(entries)
                .any(|(stored, entry)| !stored.matches_entry(entry));
        if queue_changed {
            self.queue = entries.iter().cloned().map(Into::into).collect();
        }
        let live_blocks = entries
            .iter()
            .filter_map(|entry| entry.block)
            .map(|id| id.0)
            .collect::<HashSet<_>>();
        let blocks_before = self.handoff_blocks.len();
        self.handoff_blocks
            .retain(|block| live_blocks.contains(&block.id));
        let blocks_changed = self.handoff_blocks.len() != blocks_before;
        let mut index_cleared = false;
        if self.index.is_some_and(|i| i >= self.queue.len()) {
            self.index = None;
            self.position = Duration::ZERO;
            self.cursor_gen = self.cursor_gen.wrapping_add(1);
            index_cleared = true;
        }
        let version_changed = self.version != 6;
        self.version = 6;
        if queue_changed || blocks_changed || index_cleared || version_changed {
            self.bump_structure_gen();
        }
    }
    pub fn sync_cursor(&mut self, index: Option<usize>, position: Duration) {
        let valid_index = index.filter(|&i| i < self.queue.len());
        let valid_position = if valid_index.is_some() {
            position
        } else {
            Duration::ZERO
        };
        if self.index != valid_index || self.position != valid_position {
            self.index = valid_index;
            self.position = valid_position;
            self.cursor_gen = self.cursor_gen.wrapping_add(1);
            self.bump_structure_gen();
        }
    }
    pub fn update_cursor(&mut self, status: &PlayerStatus) {
        self.update_cursor_fields(status.index, status.position, status.playback_mode);
    }
    pub fn update_cursor_fields(
        &mut self,
        index: Option<usize>,
        position: Duration,
        mode: PlaybackMode,
    ) {
        let next_mode: WirePlaybackMode = mode.into();
        if self.index != index || self.position != position || self.mode != next_mode {
            self.index = index;
            self.position = position;
            self.mode = next_mode;
            self.cursor_gen = self.cursor_gen.wrapping_add(1);
        }
    }
    pub fn cursor(&self) -> SessionCursor {
        SessionCursor {
            version: CURSOR_VERSION,
            session_id: self.session_id,
            queue_revision: self.queue_revision,
            cursor_epoch: self.cursor_epoch,
            index: self.index,
            position: self.position,
            mode: self.mode,
        }
    }
    pub fn queue_entries(&self) -> Vec<QueueEntry> {
        self.queue.iter().map(QueueEntry::from).collect()
    }
    pub fn playback_mode(&self) -> PlaybackMode {
        self.mode.into()
    }
    pub fn write(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context("Session store has no directory")?;
        fs::create_dir_all(dir).context("Create session directory")?;
        let temporary = path.with_extension("json.tmp");
        let file = File::create(&temporary).context("Create temporary session store")?;
        let mut writer = std::io::BufWriter::new(file);
        serde_json::to_writer(&mut writer, self).context("Write session store")?;
        writer.flush().context("Flush session store")?;
        let file = writer
            .into_inner()
            .map_err(|err| err.into_error())
            .context("Finalize session store writer")?;
        file.sync_all().context("Sync session store")?;
        fs::rename(&temporary, path).context("Publish session store")?;
        match fs::remove_file(cursor_path(path)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Remove stale session cursor"),
        }
        #[cfg(unix)]
        File::open(dir)?
            .sync_all()
            .context("Sync session directory")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{HandoffBlock, SessionState, StoredInterruptedItem, StoredItem, Uuid};
    use playback::PlaybackMode;
    use playback::player::{HandoffBlockId, InterruptedItem, PlayingItem, QueueEntry, ServiceItem};
    use std::fs;
    use std::slice;

    #[test]
    fn the_stored_playback_mode_is_read_back_as_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        for mode in [
            PlaybackMode::Sequential,
            PlaybackMode::RepeatOne,
            PlaybackMode::RepeatAll,
            PlaybackMode::Shuffle,
        ] {
            let state = SessionState {
                mode: mode.into(),
                ..SessionState::default()
            };
            state.write(&path).unwrap();
            assert_eq!(SessionState::read(&path).unwrap().playback_mode(), mode);
        }
    }

    #[test]
    fn subsonic_queue_item_roundtrips_as_secret_free_identity() {
        let item = PlayingItem::from(ServiceItem {
            library_id: Uuid::new_v4(),
            track: "remote-track-42".to_owned(),
        });
        let stored = StoredItem::from(item.clone());
        let encoded = serde_json::to_string(&stored).unwrap();
        assert_eq!(
            PlayingItem::from(serde_json::from_str::<StoredItem>(&encoded).unwrap()),
            item
        );
        for marker in ["t=", "s=", "p=", "password"] {
            assert!(!encoded.contains(marker));
        }
    }

    #[test]
    fn unsupported_session_version_starts_with_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let unsupported = serde_json::json!({
            "version": 4,
            "session_id": Uuid::new_v4(),
            "queue_revision": 9,
            "queue": [{"type": "unknown"}],
            "index": 0,
            "position": 1,
            "mode": 0,
        });
        fs::write(&path, serde_json::to_vec(&unsupported).unwrap()).unwrap();

        let state = SessionState::read(&path).unwrap();

        assert!(state.queue_entries().is_empty());
        assert_eq!(state.queue_revision, 0);
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["version"], 6);
    }

    #[test]
    fn handoff_record_is_dropped_when_its_last_queue_tag_leaves() {
        let id = HandoffBlockId(Uuid::new_v4());
        let mut state = SessionState::default();
        state.handoff_blocks.push(HandoffBlock {
            id: id.0,
            interrupted: StoredInterruptedItem::Nothing {
                playback_mode: None,
            },
            source: None,
        });
        let item = PlayingItem::from(ServiceItem {
            library_id: Uuid::new_v4(),
            track: "block-track".to_owned(),
        });
        let entry = QueueEntry {
            item: item.clone(),
            block: Some(id),
            origin: None,
        };
        state.update_queue(slice::from_ref(&entry));
        assert_eq!(state.handoff_blocks.len(), 1);
        state.update_queue(&[QueueEntry {
            item,
            block: None,
            origin: None,
        }]);
        assert!(state.handoff_blocks.is_empty());
    }

    #[test]
    fn tagged_queue_and_interruption_record_roundtrip_together() {
        let id = HandoffBlockId(Uuid::new_v4());
        let item = PlayingItem::from(ServiceItem {
            library_id: Uuid::new_v4(),
            track: "tagged-track".to_owned(),
        });
        let mut state = SessionState::default();
        state.update_queue(&[QueueEntry {
            item: item.clone(),
            block: Some(id),
            origin: None,
        }]);
        state.add_handoff_block(
            id,
            InterruptedItem::Nothing {
                playback_mode: None,
            },
            None,
        );
        let encoded = serde_json::to_vec(&state).unwrap();
        let restored: SessionState = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(restored, state);
        assert_eq!(restored.queue_entries()[0].block, Some(id));
        assert!(restored.handoff_block(id).is_some());
    }

    #[test]
    fn cursor_sidecar_overlays_valid_cursor_and_structural_write_cleans_it_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let item_a = PlayingItem::from(ServiceItem {
            library_id: Uuid::new_v4(),
            track: "track-a".to_owned(),
        });
        let item_b = PlayingItem::from(ServiceItem {
            library_id: Uuid::new_v4(),
            track: "track-b".to_owned(),
        });

        let mut state = SessionState {
            queue_revision: 3,
            cursor_epoch: 1,
            ..SessionState::default()
        };
        state.update_queue(&[QueueEntry::untagged(item_a), QueueEntry::untagged(item_b)]);
        state.update_cursor_fields(
            Some(0),
            std::time::Duration::from_secs(10),
            PlaybackMode::Sequential,
        );
        state.write(&path).unwrap();

        // Write a lightweight cursor sidecar advancing position, index, and mode.
        state.update_cursor_fields(
            Some(1),
            std::time::Duration::from_secs(42),
            PlaybackMode::Shuffle,
        );
        state.cursor().write(&path).unwrap();
        assert!(super::cursor_path(&path).exists());

        let restored = SessionState::read(&path).unwrap();
        assert_eq!(restored.index, Some(1));
        assert_eq!(restored.position, std::time::Duration::from_secs(42));
        assert_eq!(restored.playback_mode(), PlaybackMode::Shuffle);

        // A structural write bumps cursor_epoch and removes the stale sidecar.
        state.cursor_epoch += 1;
        state.write(&path).unwrap();
        assert!(!super::cursor_path(&path).exists());
    }

    #[test]
    fn cursor_sidecar_rejects_stale_epoch_revision_session_or_oob_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let item = PlayingItem::from(ServiceItem {
            library_id: Uuid::new_v4(),
            track: "only-track".to_owned(),
        });

        let mut state = SessionState {
            queue_revision: 5,
            cursor_epoch: 2,
            ..SessionState::default()
        };
        state.update_queue(&[QueueEntry::untagged(item)]);
        state.update_cursor_fields(
            Some(0),
            std::time::Duration::from_secs(15),
            PlaybackMode::Sequential,
        );
        state.write(&path).unwrap();

        let base_cursor = state.cursor();

        // Mismatched cursor_epoch
        let mut bad_epoch = base_cursor.clone();
        bad_epoch.cursor_epoch = 1;
        bad_epoch.position = std::time::Duration::from_secs(99);
        bad_epoch.write(&path).unwrap();
        assert_eq!(
            SessionState::read(&path).unwrap().position,
            std::time::Duration::from_secs(15)
        );

        // Mismatched queue_revision
        let mut bad_rev = base_cursor.clone();
        bad_rev.queue_revision = 4;
        bad_rev.position = std::time::Duration::from_secs(99);
        bad_rev.write(&path).unwrap();
        assert_eq!(
            SessionState::read(&path).unwrap().position,
            std::time::Duration::from_secs(15)
        );

        // Mismatched session_id
        let mut bad_session = base_cursor.clone();
        bad_session.session_id = Uuid::new_v4();
        bad_session.position = std::time::Duration::from_secs(99);
        bad_session.write(&path).unwrap();
        assert_eq!(
            SessionState::read(&path).unwrap().position,
            std::time::Duration::from_secs(15)
        );

        // Out-of-bounds index
        let mut bad_index = base_cursor;
        bad_index.index = Some(1);
        bad_index.position = std::time::Duration::from_secs(99);
        bad_index.write(&path).unwrap();
        let restored = SessionState::read(&path).unwrap();
        assert_eq!(restored.index, Some(0));
        assert_eq!(restored.position, std::time::Duration::from_secs(15));
    }

    #[test]
    fn update_queue_clears_out_of_bounds_index_and_resets_position() {
        let items = (0..3)
            .map(|i| {
                QueueEntry::untagged(PlayingItem::from(ServiceItem {
                    library_id: Uuid::new_v4(),
                    track: format!("track-{i}"),
                }))
            })
            .collect::<Vec<_>>();
        let mut state = SessionState::default();
        state.update_queue(&items);
        state.update_cursor_fields(
            Some(5),
            std::time::Duration::from_secs(42),
            PlaybackMode::Sequential,
        );
        let structure_before = state.structure_gen;
        let cursor_before = state.cursor_gen;

        state.update_queue(&items);

        assert_eq!(state.index, None);
        assert_eq!(state.position, std::time::Duration::ZERO);
        assert!(state.structure_gen > structure_before);
        assert!(state.cursor_gen > cursor_before);
    }

    #[test]
    fn read_clears_out_of_bounds_index_from_v6_session_without_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let library_id = Uuid::new_v4();
        let raw = serde_json::json!({
            "version": 6,
            "session_id": Uuid::new_v4(),
            "queue_revision": 4,
            "cursor_epoch": 1,
            "queue": [
                {
                    "item": { "type": "library_track", "library_id": library_id, "track": "t1" },
                    "block": null
                },
                {
                    "item": { "type": "library_track", "library_id": library_id, "track": "t2" },
                    "block": null
                },
                {
                    "item": { "type": "library_track", "library_id": library_id, "track": "t3" },
                    "block": null
                }
            ],
            "handoff_blocks": [],
            "index": 5,
            "position": { "secs": 37, "nanos": 0 },
            "mode": "Sequential"
        });
        fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(!super::cursor_path(&path).exists());

        let restored = SessionState::read(&path).unwrap();

        assert_eq!(restored.queue_entries().len(), 3);
        assert_eq!(restored.index, None);
        assert_eq!(restored.position, std::time::Duration::ZERO);
    }
}
