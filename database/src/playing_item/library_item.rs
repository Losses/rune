use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use anyhow::Result;
use async_trait::async_trait;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use fsio::FsIo;
use playback::player::PlayingItem;

use crate::actions::{
    cover_art::{
        bake_cover_art_by_file_ids, get_cover_art_id_by_track_id, get_primary_color_by_cover_art_id,
    },
    file::{file_ids_by_uuid, get_files_by_ids},
    metadata::get_metadata_summary_by_file_ids,
};

use super::{MediaFileHandle, PlayingFileMetadataProvider, PlayingItemMetadataSummary};

pub async fn extract_in_library_ids(
    main_db: &DatabaseConnection,
    items: &[PlayingItem],
) -> Result<HashMap<PlayingItem, i32>> {
    let file_uuids = items
        .iter()
        .filter_map(|item| match item {
            PlayingItem::LibraryTrack { track, .. } => Uuid::parse_str(track).ok(),
            _ => None,
        })
        .collect::<Vec<_>>();
    let ids = file_ids_by_uuid(main_db, &file_uuids).await?;
    Ok(items
        .iter()
        .filter_map(|item| match item {
            PlayingItem::LibraryTrack { track, .. } => Uuid::parse_str(track)
                .ok()
                .and_then(|file_uuid| ids.get(&file_uuid).map(|id| (item.clone(), *id))),
            _ => None,
        })
        .collect())
}

pub struct LibraryItemProcessor;

#[async_trait]
impl PlayingFileMetadataProvider for LibraryItemProcessor {
    async fn get_file_handle(
        &self,
        _fsio: &FsIo,
        main_db: &DatabaseConnection,
        items: &[PlayingItem],
    ) -> Result<Vec<MediaFileHandle>> {
        let in_library_ids = extract_in_library_ids(main_db, items).await?;
        let id_to_item: HashMap<i32, &PlayingItem> = in_library_ids
            .iter()
            .map(|(item, item_id)| (*item_id, item))
            .collect();

        Ok(get_files_by_ids(
            main_db,
            &in_library_ids.values().copied().collect::<Vec<_>>(),
        )
        .await?
        .into_iter()
        .map(|x| {
            let id = x.id;
            let mut handle: MediaFileHandle = x.into();
            if let Some(&item) = id_to_item.get(&id) {
                handle.item = item.clone();
            }
            handle
        })
        .collect())
    }

    async fn get_file_path(
        &self,
        fsio: &FsIo,
        lib_path: &Path,
        main_db: &DatabaseConnection,
        items: &[PlayingItem],
    ) -> Result<HashMap<PlayingItem, PathBuf>> {
        let handles = self.get_file_handle(fsio, main_db, items).await?;

        // `canonicalize_path` is synchronous filesystem work: on OpenDAL backends
        // it blocks the calling thread on a runtime, which must not be an async
        // worker, so the loop runs on a blocking worker like `materialized_path`.
        let fsio = fsio.clone();
        let lib_path = lib_path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let mut result: HashMap<PlayingItem, PathBuf> = HashMap::new();

            for handle in handles {
                // A track whose audio is not materialized locally has no usable
                // host path: its directory and filename may even be empty, which
                // would collapse the join onto the library root. Skipping it here
                // keeps consumers, such as lyric lookup, from resolving files the
                // track does not own. Mirrors the guard in
                // `crate::actions::file::access::row_path`.
                if !handle.local_available || handle.file_name.is_empty() {
                    continue;
                }

                let relative = Path::new(&handle.directory).join(&handle.file_name);
                let file_path = match fsio.library_path_prefix(&lib_path) {
                    Some(prefix) => fsio.canonicalize_path(&prefix.join(&relative))?,
                    None => {
                        if !fsio.is_file_sync(&relative)? {
                            continue;
                        }
                        relative
                    }
                };

                result.insert(handle.item.clone(), file_path);
            }

            Ok(result)
        })
        .await?
    }

    async fn get_metadata_summary(
        &self,
        _fsio: &FsIo,
        main_db: &DatabaseConnection,
        items: &[PlayingItem],
    ) -> Result<Vec<PlayingItemMetadataSummary>> {
        let in_library_ids = extract_in_library_ids(main_db, items).await?;
        let id_to_item: HashMap<i32, &PlayingItem> = in_library_ids
            .iter()
            .map(|(item, item_id)| (*item_id, item))
            .collect();

        let result: Vec<PlayingItemMetadataSummary> =
            get_metadata_summary_by_file_ids(main_db, in_library_ids.values().copied().collect())
                .await?
                .into_iter()
                .map(|x| {
                    let id = x.id;
                    let mut summary: PlayingItemMetadataSummary = x.into();
                    if let Some(&item) = id_to_item.get(&id) {
                        summary.item = item.clone();
                    }
                    summary
                })
                .collect();

        Ok(result)
    }

    async fn bake_cover_art(
        &self,
        fsio: &FsIo,
        _lib_path: &Path,
        main_db: &DatabaseConnection,
        items: &[PlayingItem],
    ) -> Result<HashMap<PlayingItem, String>> {
        let in_library_ids = extract_in_library_ids(main_db, items).await?;
        let id_to_item: HashMap<i32, &PlayingItem> = in_library_ids
            .iter()
            .map(|(item, item_id)| (*item_id, item))
            .collect();

        let result: HashMap<i32, String> =
            bake_cover_art_by_file_ids(fsio, main_db, in_library_ids.values().copied().collect())
                .await?;

        let mut converted_result = HashMap::with_capacity(result.len());

        for (id, cover_art) in result {
            converted_result.insert(
                id_to_item
                    .get(&id)
                    .map(|item| (*item).clone())
                    .unwrap_or(PlayingItem::Unknown),
                cover_art,
            );
        }

        Ok(converted_result)
    }

    async fn get_cover_art_primary_color(
        &self,
        _fsio: &FsIo,
        _lib_path: &Path,
        main_db: &DatabaseConnection,
        item: &PlayingItem,
    ) -> Option<i32> {
        let track_id = match item {
            PlayingItem::LibraryTrack { track, .. } => {
                let file_uuid = Uuid::parse_str(track).ok()?;
                file_ids_by_uuid(main_db, &[file_uuid])
                    .await
                    .ok()?
                    .get(&file_uuid)
                    .copied()
            }
            PlayingItem::Online(_, Some(file)) => Some(file.id),
            _ => None,
        }?;

        let cover_art_id = match get_cover_art_id_by_track_id(main_db, track_id).await {
            Ok(Some(id)) => Some(id),
            _ => None,
        }?;

        get_primary_color_by_cover_art_id(main_db, cover_art_id)
            .await
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::media_files;
    use crate::test_fixtures::causal_library::SqlLibrary;
    use fsio::{DirWalk, FileIo, FileIoError, FileStream, FsNode, OpenMode, StorageLocation};
    use sea_orm::{EntityTrait, Set};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio_util::sync::CancellationToken;

    struct TreeRelativeFsIo {
        existing_relative: PathBuf,
        canonicalize_called: Arc<AtomicBool>,
    }

    #[async_trait]
    impl FileIo for TreeRelativeFsIo {
        fn name(&self) -> &'static str {
            "mock-tree-relative"
        }

        fn storage(&self) -> StorageLocation {
            StorageLocation::Local
        }

        fn library_path_prefix<'a>(&self, _root: &'a Path) -> Option<&'a Path> {
            None
        }

        fn open(
            &self,
            _path: &Path,
            _open_mode: OpenMode,
        ) -> Result<Box<dyn FileStream>, FileIoError> {
            Err(FileIoError::NotSupported("open".into()))
        }

        async fn open_async(
            &self,
            _path: &Path,
            _open_mode: OpenMode,
        ) -> Result<Box<dyn FileStream>, FileIoError> {
            Err(FileIoError::NotSupported("open_async".into()))
        }

        fn read(&self, _path: &Path) -> Result<Vec<u8>, FileIoError> {
            Err(FileIoError::NotSupported("read".into()))
        }

        fn read_to_string(&self, _path: &Path) -> Result<String, FileIoError> {
            Err(FileIoError::NotSupported("read_to_string".into()))
        }

        async fn write(&self, _path: &Path, _contents: &[u8]) -> Result<(), FileIoError> {
            Err(FileIoError::NotSupported("write".into()))
        }

        async fn write_string(&self, _path: &Path, _contents: &str) -> Result<(), FileIoError> {
            Err(FileIoError::NotSupported("write_string".into()))
        }

        async fn create_dir(&self, _parent: &Path, _name: &str) -> Result<PathBuf, FileIoError> {
            Err(FileIoError::NotSupported("create_dir".into()))
        }

        fn create_dir_all(&self, _path: &Path) -> Result<(), FileIoError> {
            Err(FileIoError::NotSupported("create_dir_all".into()))
        }

        async fn read_dir(&self, _path: &Path) -> Result<Vec<FsNode>, FileIoError> {
            Err(FileIoError::NotSupported("read_dir".into()))
        }

        async fn remove_file(&self, _path: &Path) -> Result<(), FileIoError> {
            Err(FileIoError::NotSupported("remove_file".into()))
        }

        async fn remove_dir_all(&self, _path: &Path) -> Result<(), FileIoError> {
            Err(FileIoError::NotSupported("remove_dir_all".into()))
        }

        fn walk_dir(
            &self,
            _path: &Path,
            _follow_links: bool,
            _cancel: Option<&CancellationToken>,
        ) -> Result<DirWalk, FileIoError> {
            Err(FileIoError::NotSupported("walk_dir".into()))
        }

        fn exists(&self, path: &Path) -> Result<bool, FileIoError> {
            Ok(path == self.existing_relative)
        }

        async fn is_file(&self, path: &Path) -> Result<bool, FileIoError> {
            Ok(path == self.existing_relative)
        }

        fn is_file_sync(&self, path: &Path) -> Result<bool, FileIoError> {
            Ok(path == self.existing_relative)
        }

        async fn is_dir(&self, _path: &Path) -> Result<bool, FileIoError> {
            Ok(false)
        }

        fn canonicalize_path(&self, _path: &Path) -> Result<PathBuf, FileIoError> {
            self.canonicalize_called.store(true, Ordering::SeqCst);
            Err(FileIoError::NotSupported("canonicalize_path".into()))
        }

        fn canonicalize_path_str(&self, _path: &str) -> Result<PathBuf, FileIoError> {
            self.canonicalize_called.store(true, Ordering::SeqCst);
            Err(FileIoError::NotSupported("canonicalize_path_str".into()))
        }

        fn canonicalize(&self, _path: &Path) -> Result<FsNode, FileIoError> {
            self.canonicalize_called.store(true, Ordering::SeqCst);
            Err(FileIoError::NotSupported("canonicalize".into()))
        }

        fn canonicalize_str(&self, _path: &str) -> Result<FsNode, FileIoError> {
            self.canonicalize_called.store(true, Ordering::SeqCst);
            Err(FileIoError::NotSupported("canonicalize_str".into()))
        }

        fn modified_time(&self, _path: &Path) -> Result<u64, FileIoError> {
            Err(FileIoError::NotSupported("modified_time".into()))
        }

        async fn ensure_file(&self, _path: &Path) -> Result<FsNode, FileIoError> {
            Err(FileIoError::NotSupported("ensure_file".into()))
        }

        async fn ensure_directory(&self, _path: &Path) -> Result<FsNode, FileIoError> {
            Err(FileIoError::NotSupported("ensure_directory".into()))
        }
    }

    #[tokio::test]
    async fn get_file_path_returns_tree_relative_path_when_prefix_is_none() -> Result<()> {
        let library_id = Uuid::new_v4();
        let library = SqlLibrary::new(library_id, Uuid::new_v4()).await?;

        let present_uuid = Uuid::new_v4();
        let missing_uuid = Uuid::new_v4();

        for (uuid, file_name) in [(present_uuid, "song.flac"), (missing_uuid, "missing.flac")] {
            media_files::Entity::insert(media_files::ActiveModel {
                file_name: Set(file_name.into()),
                directory: Set("Artist/Album".into()),
                extension: Set("flac".into()),
                file_hash: Set(String::new()),
                last_modified: Set(String::new()),
                sample_rate: Set(44100),
                duration: Set(1.into()),
                source_uuid: Set(uuid.to_string()),
                local_available: Set(true),
                ..Default::default()
            })
            .exec(&library.db)
            .await?;
        }

        let present_item = PlayingItem::LibraryTrack {
            library_id,
            track: present_uuid.to_string(),
        };
        let missing_item = PlayingItem::LibraryTrack {
            library_id,
            track: missing_uuid.to_string(),
        };

        let canonicalize_called = Arc::new(AtomicBool::new(false));
        let fsio = FsIo::from_inner(Arc::new(TreeRelativeFsIo {
            existing_relative: PathBuf::from("Artist/Album").join("song.flac"),
            canonicalize_called: Arc::clone(&canonicalize_called),
        }));

        let lib_path =
            Path::new("content://com.android.externalstorage.documents/tree/primary%3AMusic");
        let paths = LibraryItemProcessor
            .get_file_path(
                &fsio,
                lib_path,
                &library.db,
                &[present_item.clone(), missing_item.clone()],
            )
            .await?;

        assert!(
            !canonicalize_called.load(Ordering::SeqCst),
            "canonicalize_path must not be called when library_path_prefix returns None"
        );
        assert_eq!(
            paths.get(&present_item),
            Some(&PathBuf::from("Artist/Album").join("song.flac"))
        );
        assert!(
            !paths.contains_key(&missing_item),
            "missing tree-relative file must be skipped"
        );
        Ok(())
    }
}
