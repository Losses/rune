//! Apple Music's playlist folders as Rune's playlist groups. A playlist in the root folder is in
//! the group of Apple Music's playlists, `APPLE_MUSIC_PLAYLIST_GROUP`; one in a folder is in the
//! group named after the folder, and one in a folder in a folder in the group of their names
//! joined by `FOLDER_SEPARATOR`, outermost first, as `Work / Focus`. A group names the folder it
//! is written back to the same way, so a group and its folder always name each other. A folder
//! without a name adds nothing to the group of what it holds, which is its parent's.

use std::collections::{HashMap, HashSet, VecDeque};

use apple_music::models::PlaylistFolderChild;

use crate::apple_music_binding::{AppleError, AppleMusicBinding};
use crate::apple_music_translate::APPLE_MUSIC_PLAYLIST_GROUP;

/// What joins the names of nested folders in a group's name.
pub(crate) const FOLDER_SEPARATOR: &str = " / ";

/// How many folders are read at most, a guard against an answer that never ends.
const MAX_FOLDERS: usize = 1000;

/// How deep folders are followed at most.
const MAX_DEPTH: usize = 16;

/// The folders of the user's library playlists, as read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Folders {
    /// The root folder's id.
    root: String,
    /// Each folder's id, by the group it stands for. Of two folders with the same names the
    /// first read stays.
    by_group: HashMap<String, String>,
    /// The group of each playlist in a folder other than the root, by playlist id.
    groups: HashMap<String, String>,
}

/// The names of the folders `group` stands for, outermost first; none for the root.
pub(crate) fn folder_path(group: &str) -> Vec<&str> {
    if group.trim().is_empty()
        || group
            .trim()
            .eq_ignore_ascii_case(APPLE_MUSIC_PLAYLIST_GROUP)
    {
        return Vec::new();
    }
    group
        .split(FOLDER_SEPARATOR)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect()
}

/// The group a folder at `path`, outermost first, stands for.
pub(crate) fn group_of(path: &[String]) -> String {
    let names: Vec<&str> = path
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        APPLE_MUSIC_PLAYLIST_GROUP.to_owned()
    } else {
        names.join(FOLDER_SEPARATOR)
    }
}

impl Folders {
    /// The group of the playlist `id`: its folder's, or that of Apple Music's playlists when it
    /// is in the root folder.
    pub(crate) fn group(&self, id: &str) -> String {
        self.groups
            .get(id)
            .cloned()
            .unwrap_or_else(|| APPLE_MUSIC_PLAYLIST_GROUP.to_owned())
    }

    /// Reads every folder, from the root down, breadth first. A folder Apple lists twice, or
    /// one past the bounds, is not followed.
    pub(crate) async fn read(binding: &AppleMusicBinding) -> Result<Self, AppleError> {
        let root = match binding.read_playlist_root_folder().await {
            Ok(root) => root,
            // An account without playlist folders gets a 404 or an empty list for the root
            // folder: it has no folders, and every playlist is in the root.
            Err(AppleError::NotFound) => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let mut folders = Self {
            root: root.id.clone(),
            ..Self::default()
        };
        let mut seen = HashSet::from([root.id.clone()]);
        let mut queue = VecDeque::from([(root.id, Vec::<String>::new())]);
        while let Some((id, path)) = queue.pop_front() {
            let group = group_of(&path);
            for child in binding.read_playlist_folder_children(&id).await? {
                match child {
                    PlaylistFolderChild::Playlist(playlist) => {
                        if !path.is_empty() {
                            folders.groups.entry(playlist.id).or_insert(group.clone());
                        }
                    }
                    PlaylistFolderChild::Folder(folder) => {
                        if path.len() >= MAX_DEPTH
                            || seen.len() >= MAX_FOLDERS
                            || !seen.insert(folder.id.clone())
                        {
                            continue;
                        }
                        let mut inner = path.clone();
                        inner.push(folder.name().to_owned());
                        let inner_group = group_of(&inner);
                        if inner_group != APPLE_MUSIC_PLAYLIST_GROUP {
                            folders
                                .by_group
                                .entry(inner_group)
                                .or_insert(folder.id.clone());
                        }
                        queue.push_back((folder.id, inner));
                    }
                    PlaylistFolderChild::Other(_) => {}
                }
            }
        }
        Ok(folders)
    }

    /// The id of the folder that stands for `group`, if Apple listed it or a sync made it.
    pub(crate) fn folder_of(&self, group: &str) -> Option<&str> {
        self.by_group.get(group).map(String::as_str)
    }

    /// Notes that the folder `id`, just made, stands for `group`.
    pub(crate) fn note_folder(&mut self, group: String, id: String) {
        self.by_group.insert(group, id);
    }

    /// The folder a folder made in `parent` is asked to be made in: None for the root folder,
    /// which Apple makes it in when it is asked for none.
    pub(crate) fn parent_of_made<'a>(&self, parent: Option<&'a str>) -> Option<&'a str> {
        parent.filter(|parent| *parent != self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_and_its_folders_name_each_other() {
        assert_eq!(folder_path("Apple Music"), Vec::<&str>::new());
        assert_eq!(folder_path(" apple music "), Vec::<&str>::new());
        assert_eq!(folder_path(""), Vec::<&str>::new());
        assert_eq!(folder_path("Work"), ["Work"]);
        assert_eq!(folder_path("Work / Focus"), ["Work", "Focus"]);
        assert_eq!(folder_path("Work /  / Focus "), ["Work", "Focus"]);
        for group in ["Work", "Work / Focus"] {
            let path: Vec<String> = folder_path(group).into_iter().map(str::to_owned).collect();
            assert_eq!(group_of(&path), group);
        }
        assert_eq!(group_of(&[]), "Apple Music");
        // A folder without a name adds nothing.
        assert_eq!(group_of(&["".into(), " ".into()]), "Apple Music");
        assert_eq!(group_of(&["Work".into(), "".into()]), "Work");
    }
}
