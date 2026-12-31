//! Receivers for Rune's own file dialog. Each request runs on its own task,
//! so a slow drive or a slow thumbnailer never holds up the next folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Error, Result};
use fsio::{DirEntryDetails, EntryKind, FsIo};
use fsio_browse::{
    BrowseError, KnownFolder, Location, PathTarget, Place, PlaceName, Root, Thumbnail,
    ThumbnailSize, Thumbnailer, Volume, VolumeKind, create_folder, home_dir, inspect,
    list_directory, rename_entry, resolve_typed_path, system_places,
};
use rinf::{DartSignal, RustSignalBinary};
use tokio::sync::Semaphore;
use tokio::task;

use crate::macros::{StandaloneRequestReceiver, answer_node_request};
use crate::messages::*;
use crate::request_error::ExpectedRequestError;
use crate::utils::{RinfRustSignal, opendal_config_from_service};

/// Thumbnails drawn at the same time. A platform thumbnailer can take a
/// while on a large video; more at once would only slow every one of them.
const THUMBNAIL_WORKERS: usize = 4;

/// The edge range a thumbnail request may ask for, in pixels.
const THUMBNAIL_EDGES: (u32, u32) = (16, 1024);

fn emit(signal: &dyn RinfRustSignal) {
    signal.send_to_dart();
}

fn dialog_error(error: BrowseError) -> Error {
    let failure = match error {
        BrowseError::NotFound => FileDialogFailure::NotFound,
        BrowseError::NotADirectory => FileDialogFailure::NotAFolder,
        BrowseError::PermissionDenied => FileDialogFailure::PermissionDenied,
        BrowseError::AlreadyExists => FileDialogFailure::AlreadyExists,
        BrowseError::InvalidName => FileDialogFailure::InvalidName,
        BrowseError::Unavailable(detail) => {
            log::warn!("File dialog storage unavailable: {detail}");
            FileDialogFailure::Unavailable
        }
    };
    ExpectedRequestError::FileDialog { failure }.into()
}

fn open_root(root: &FileDialogRoot) -> Result<FsIo> {
    match root {
        FileDialogRoot::FileSystem => Root::FileSystem.open().map_err(dialog_error),
        FileDialogRoot::DocumentTree { uri } => Root::DocumentTree { uri: uri.clone() }
            .open()
            .map_err(dialog_error),
        FileDialogRoot::OpenDal { service } => FsIo::new_opendal(
            opendal_config_from_service(service),
            tokio::runtime::Handle::current(),
        )
        .map_err(|error| dialog_error(BrowseError::from(error))),
    }
}

fn location_message_for(root: &FileDialogRoot, path: &Path) -> FileDialogLocation {
    let raw = path.to_string_lossy().into_owned();
    let normalized = if matches!(root, FileDialogRoot::OpenDal { .. }) {
        raw.replace('\\', "/")
    } else {
        raw
    };
    FileDialogLocation {
        root: root.clone(),
        path: normalized,
    }
}

fn location_message(root: &Root, path: &Path) -> FileDialogLocation {
    let msg_root = match root {
        Root::FileSystem => FileDialogRoot::FileSystem,
        Root::DocumentTree { uri } => FileDialogRoot::DocumentTree { uri: uri.clone() },
    };
    location_message_for(&msg_root, path)
}

fn normalize_opendal_typed_path(typed: &str, current: &Path) -> PathBuf {
    let raw = typed.trim().replace('\\', "/");
    let mut segments: Vec<&str> = Vec::new();
    let current_str;
    if !raw.starts_with('/') {
        current_str = current.to_string_lossy().replace('\\', "/");
        for part in current_str.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    segments.pop();
                }
                other => segments.push(other),
            }
        }
    }
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        PathBuf::new()
    } else {
        PathBuf::from(segments.join("/"))
    }
}

fn place_message(place: Place) -> FileDialogPlace {
    FileDialogPlace {
        location: location_message(&place.location.root, &place.location.path),
        name: match place.name {
            PlaceName::Known(folder) => FileDialogPlaceName::Known {
                folder: match folder {
                    KnownFolder::Home => FileDialogKnownFolder::Home,
                    KnownFolder::Desktop => FileDialogKnownFolder::Desktop,
                    KnownFolder::Documents => FileDialogKnownFolder::Documents,
                    KnownFolder::Downloads => FileDialogKnownFolder::Downloads,
                    KnownFolder::Music => FileDialogKnownFolder::Music,
                    KnownFolder::Pictures => FileDialogKnownFolder::Pictures,
                    KnownFolder::Videos => FileDialogKnownFolder::Videos,
                },
            },
            PlaceName::Custom(name) => FileDialogPlaceName::Custom { name },
        },
    }
}

fn volume_message(volume: Volume) -> FileDialogVolume {
    FileDialogVolume {
        location: location_message(&volume.location.root, &volume.location.path),
        label: volume.label,
        kind: match volume.kind {
            VolumeKind::System => FileDialogVolumeKind::System,
            VolumeKind::Fixed => FileDialogVolumeKind::Fixed,
            VolumeKind::Removable => FileDialogVolumeKind::Removable,
            VolumeKind::Optical => FileDialogVolumeKind::Optical,
            VolumeKind::Network => FileDialogVolumeKind::Network,
        },
        space: volume.space.map(|space| FileDialogVolumeSpace {
            total: space.total,
            available: space.available,
        }),
    }
}

fn entry_message(root: &FileDialogRoot, entry: DirEntryDetails) -> FileDialogEntry {
    FileDialogEntry {
        location: location_message_for(root, &entry.path),
        name: entry.name,
        kind: match entry.kind {
            EntryKind::Directory => FileDialogEntryKind::Folder,
            EntryKind::File => FileDialogEntryKind::File,
            EntryKind::Other => FileDialogEntryKind::Other,
        },
        size: entry.size,
        modified: entry.modified,
        hidden: entry.hidden,
    }
}

async fn list_places(
    _: &ListFileDialogPlacesRequest,
) -> Result<Option<ListFileDialogPlacesResponse>> {
    let places = task::spawn_blocking(system_places).await?;
    Ok(Some(ListFileDialogPlacesResponse {
        pinned: places.pinned.into_iter().map(place_message).collect(),
        folders: places.folders.into_iter().map(place_message).collect(),
        volumes: places.volumes.into_iter().map(volume_message).collect(),
        call_id: None,
    }))
}

async fn resolve_path(
    request: &ResolveFileDialogPathRequest,
) -> Result<Option<ResolveFileDialogPathResponse>> {
    let current_path = PathBuf::from(&request.current.path);
    let path = match &request.current.root {
        FileDialogRoot::FileSystem => {
            resolve_typed_path(&request.typed, &current_path, home_dir().as_deref())
        }
        // A document tree has no home, and a leading slash means its own top.
        FileDialogRoot::DocumentTree { .. } => {
            let typed = request.typed.trim().trim_start_matches('/');
            resolve_typed_path(typed, &current_path, None)
        }
        FileDialogRoot::OpenDal { .. } => {
            normalize_opendal_typed_path(&request.typed, &current_path)
        }
    };
    let target = if matches!(request.current.root, FileDialogRoot::OpenDal { .. })
        && path.as_os_str().is_empty()
    {
        // Selecting the root of an OpenDAL share or empty bucket always names a folder.
        PathTarget::Folder
    } else {
        let fs = open_root(&request.current.root)?;
        inspect(&fs, &path).await.map_err(dialog_error)?
    };
    Ok(Some(ResolveFileDialogPathResponse {
        location: location_message_for(&request.current.root, &path),
        target: match target {
            PathTarget::Folder => FileDialogPathTarget::Folder,
            PathTarget::File => FileDialogPathTarget::File,
            PathTarget::Missing => FileDialogPathTarget::Missing,
            PathTarget::Unreachable => FileDialogPathTarget::Unreachable,
        },
        call_id: None,
    }))
}

async fn list_folder(
    request: &ListFileDialogFolderRequest,
) -> Result<Option<ListFileDialogFolderResponse>> {
    let folder_path = if matches!(request.location.root, FileDialogRoot::OpenDal { .. }) {
        normalize_opendal_typed_path(&request.location.path, Path::new(""))
    } else {
        PathBuf::from(&request.location.path)
    };
    let fs = open_root(&request.location.root)?;
    let entries = list_directory(&fs, &folder_path)
        .await
        .map_err(dialog_error)?;
    Ok(Some(ListFileDialogFolderResponse {
        entries: entries
            .into_iter()
            .map(|entry| entry_message(&request.location.root, entry))
            .collect(),
        call_id: None,
    }))
}

async fn create_dialog_folder(
    request: &CreateFileDialogFolderRequest,
) -> Result<Option<CreateFileDialogFolderResponse>> {
    if matches!(request.parent.root, FileDialogRoot::OpenDal { .. }) {
        return Err(dialog_error(BrowseError::PermissionDenied));
    }
    let parent_path = PathBuf::from(&request.parent.path);
    let fs = open_root(&request.parent.root)?;
    let created = create_folder(&fs, &parent_path, &request.name)
        .await
        .map_err(dialog_error)?;
    Ok(Some(CreateFileDialogFolderResponse {
        location: location_message_for(&request.parent.root, &created),
        call_id: None,
    }))
}

async fn rename_dialog_entry(
    request: &RenameFileDialogEntryRequest,
) -> Result<Option<RenameFileDialogEntryResponse>> {
    if matches!(request.location.root, FileDialogRoot::OpenDal { .. }) {
        return Err(dialog_error(BrowseError::PermissionDenied));
    }
    let item_path = PathBuf::from(&request.location.path);
    let fs = open_root(&request.location.root)?;
    let renamed = rename_entry(&fs, &item_path, &request.name)
        .await
        .map_err(dialog_error)?;
    Ok(Some(RenameFileDialogEntryResponse {
        location: location_message_for(&request.location.root, &renamed),
        call_id: None,
    }))
}

/// What the thumbnail receiver keeps across requests: the platform's
/// thumbnailer and the limit on how many it draws at once.
#[derive(Clone)]
struct ThumbnailWorkers {
    thumbnailer: Thumbnailer,
    permits: Arc<Semaphore>,
}

async fn answer_thumbnail(request: FetchFileDialogThumbnailRequest, workers: ThumbnailWorkers) {
    let result = async {
        let local_root = match &request.location.root {
            FileDialogRoot::FileSystem => Root::FileSystem,
            FileDialogRoot::DocumentTree { uri } => Root::DocumentTree { uri: uri.clone() },
            FileDialogRoot::OpenDal { .. } => return Ok(None),
        };
        let _permit = workers.permits.acquire().await?;
        let (smallest, largest) = THUMBNAIL_EDGES;
        let size = ThumbnailSize(request.size.clamp(smallest, largest));
        let item = Location {
            root: local_root,
            path: PathBuf::from(&request.location.path),
        };
        let fs = item.root.open().map_err(dialog_error)?;
        workers.thumbnailer.item(&fs, &item, size).await
    }
    .await;
    match result {
        Ok(drawn) => {
            let (thumbnail, pixels) = match drawn {
                Some(Thumbnail {
                    width,
                    height,
                    rgba,
                }) => (FileDialogThumbnail::Drawn { width, height }, rgba),
                None => (FileDialogThumbnail::NotDrawn, Vec::new()),
            };
            FileDialogThumbnailResponse {
                thumbnail,
                call_id: request.call_id,
            }
            .send_signal_to_dart(pixels);
        }
        Err(error) => {
            answer_node_request::<FetchFileDialogThumbnailRequest>(&request, Err(error), &emit)
        }
    }
}

/// Answer every request of a type as it arrives, each on a task of its own.
macro_rules! serve_concurrently {
    ($request:ty, $handler:ident) => {
        impl StandaloneRequestReceiver for $request {
            fn start() {
                tokio::spawn(async {
                    let receiver = <$request>::get_dart_signal_receiver();
                    while let Some(signal) = receiver.recv().await {
                        tokio::spawn(async move {
                            let request = signal.message;
                            let result = $handler(&request).await;
                            answer_node_request(&request, result, &emit);
                        });
                    }
                });
            }
        }
    };
}

serve_concurrently!(ListFileDialogPlacesRequest, list_places);
serve_concurrently!(ResolveFileDialogPathRequest, resolve_path);
serve_concurrently!(ListFileDialogFolderRequest, list_folder);
serve_concurrently!(CreateFileDialogFolderRequest, create_dialog_folder);
serve_concurrently!(RenameFileDialogEntryRequest, rename_dialog_entry);

impl StandaloneRequestReceiver for FetchFileDialogThumbnailRequest {
    fn start() {
        tokio::spawn(async {
            let receiver = FetchFileDialogThumbnailRequest::get_dart_signal_receiver();
            let workers = ThumbnailWorkers {
                thumbnailer: Thumbnailer::new(),
                permits: Arc::new(Semaphore::new(THUMBNAIL_WORKERS)),
            };
            while let Some(signal) = receiver.recv().await {
                tokio::spawn(answer_thumbnail(signal.message, workers.clone()));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::request_error::request_failure_cause;

    fn file_system(path: &Path) -> FileDialogLocation {
        location_message(&Root::FileSystem, path)
    }

    fn failure(error: &Error) -> Option<FileDialogFailure> {
        match request_failure_cause(error) {
            Some(RequestFailureCause::FileDialogFailed { failure }) => Some(failure),
            _ => None,
        }
    }

    #[tokio::test]
    async fn folders_list_and_report_typed_failures() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("track.flac"), b"flac").unwrap();
        fs::create_dir(dir.path().join("Albums")).unwrap();

        let listed = list_folder(&ListFileDialogFolderRequest {
            location: file_system(dir.path()),
            call_id: None,
        })
        .await
        .unwrap()
        .unwrap();
        let mut names: Vec<_> = listed
            .entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.kind, entry.location.path.clone()))
            .collect();
        names.sort_by(|a, b| a.0.cmp(b.0));
        assert_eq!(
            names,
            [
                (
                    "Albums",
                    FileDialogEntryKind::Folder,
                    dir.path().join("Albums").to_string_lossy().into_owned()
                ),
                (
                    "track.flac",
                    FileDialogEntryKind::File,
                    dir.path().join("track.flac").to_string_lossy().into_owned()
                ),
            ]
        );

        for (path, expected) in [
            (dir.path().join("missing"), FileDialogFailure::NotFound),
            (dir.path().join("track.flac"), FileDialogFailure::NotAFolder),
        ] {
            let error = list_folder(&ListFileDialogFolderRequest {
                location: file_system(&path),
                call_id: None,
            })
            .await
            .err()
            .unwrap();
            assert_eq!(failure(&error), Some(expected), "{path:?}");
        }
        let document_tree = list_folder(&ListFileDialogFolderRequest {
            location: FileDialogLocation {
                root: FileDialogRoot::DocumentTree {
                    uri: "content://tree".into(),
                },
                path: String::new(),
            },
            call_id: None,
        })
        .await
        .err()
        .unwrap();
        if cfg!(not(target_os = "android")) {
            assert_eq!(
                failure(&document_tree),
                Some(FileDialogFailure::Unavailable)
            );
        }
    }

    #[tokio::test]
    async fn typed_paths_resolve_against_the_current_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Albums")).unwrap();
        let resolve = |typed: &str| {
            let request = ResolveFileDialogPathRequest {
                typed: typed.to_owned(),
                current: file_system(dir.path()),
                call_id: None,
            };
            async move { resolve_path(&request).await.unwrap().unwrap() }
        };

        let albums = resolve(" Albums ").await;
        assert_eq!(albums.target, FileDialogPathTarget::Folder);
        assert_eq!(albums.location, file_system(&dir.path().join("Albums")));
        let new_file = resolve("Albums/../cover.png").await;
        assert_eq!(new_file.target, FileDialogPathTarget::Missing);
        assert_eq!(
            new_file.location,
            file_system(&dir.path().join("cover.png"))
        );
        assert_eq!(
            resolve("nowhere/cover.png").await.target,
            FileDialogPathTarget::Unreachable
        );
    }

    #[tokio::test]
    async fn folders_are_created_and_renamed_with_conflicts_reported() {
        let dir = tempfile::tempdir().unwrap();
        let created = create_dialog_folder(&CreateFileDialogFolderRequest {
            parent: file_system(dir.path()),
            name: "New folder".into(),
            call_id: None,
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            created.location,
            file_system(&dir.path().join("New folder"))
        );

        let conflict = create_dialog_folder(&CreateFileDialogFolderRequest {
            parent: file_system(dir.path()),
            name: "New folder".into(),
            call_id: None,
        })
        .await
        .err()
        .unwrap();
        assert_eq!(failure(&conflict), Some(FileDialogFailure::AlreadyExists));

        let renamed = rename_dialog_entry(&RenameFileDialogEntryRequest {
            location: created.location,
            name: "Live".into(),
            call_id: None,
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(renamed.location, file_system(&dir.path().join("Live")));
        assert!(dir.path().join("Live").is_dir());
    }

    #[tokio::test]
    async fn opendal_paths_normalize_and_resolve_root_as_folder() {
        let root = FileDialogRoot::OpenDal {
            service: OpenDalLibraryService::S3 {
                endpoint: "http://127.0.0.1:1".into(),
                bucket: "music".into(),
                region: "us-east-1".into(),
                root: "/".into(),
                access_key_id: "key".into(),
                secret_access_key: "secret".into(),
            },
        };
        assert_eq!(
            normalize_opendal_typed_path("/albums/../", Path::new("jazz")),
            PathBuf::new()
        );
        assert_eq!(
            normalize_opendal_typed_path("live\\2024", Path::new("jazz")),
            PathBuf::from("jazz/live/2024")
        );
        assert_eq!(
            normalize_opendal_typed_path("/", Path::new("jazz")),
            PathBuf::new()
        );
        assert_eq!(
            normalize_opendal_typed_path("///a//./b/../c", Path::new("jazz")),
            PathBuf::from("a/c")
        );
        assert_eq!(
            normalize_opendal_typed_path("../../../../root", Path::new("jazz/live")),
            PathBuf::from("root")
        );
        assert_eq!(
            normalize_opendal_typed_path("$HOME/music", Path::new("")),
            PathBuf::from("$HOME/music")
        );
        assert_eq!(
            normalize_opendal_typed_path("%USERPROFILE%/music", Path::new("")),
            PathBuf::from("%USERPROFILE%/music")
        );
        assert_eq!(
            normalize_opendal_typed_path("file:///tmp/music", Path::new("")),
            PathBuf::from("file:/tmp/music")
        );

        let create_error = create_dialog_folder(&CreateFileDialogFolderRequest {
            parent: FileDialogLocation {
                root: root.clone(),
                path: "jazz".into(),
            },
            name: "New folder".into(),
            call_id: None,
        })
        .await
        .err()
        .unwrap();
        assert_eq!(
            failure(&create_error),
            Some(FileDialogFailure::PermissionDenied)
        );

        let rename_error = rename_dialog_entry(&RenameFileDialogEntryRequest {
            location: FileDialogLocation {
                root: root.clone(),
                path: "jazz".into(),
            },
            name: "Renamed".into(),
            call_id: None,
        })
        .await
        .err()
        .unwrap();
        assert_eq!(
            failure(&rename_error),
            Some(FileDialogFailure::PermissionDenied)
        );

        let resolved = resolve_path(&ResolveFileDialogPathRequest {
            typed: "/".into(),
            current: FileDialogLocation {
                root: root.clone(),
                path: "jazz".into(),
            },
            call_id: None,
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(resolved.target, FileDialogPathTarget::Folder);
        assert_eq!(
            resolved.location,
            FileDialogLocation {
                root,
                path: String::new(),
            }
        );
    }
}
