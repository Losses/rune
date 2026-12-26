use fsio::{FsIo, FsNode};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    vec::IntoIter,
};
use tokio_util::sync::CancellationToken;

fn is_audio_file(entry: &FsNode) -> bool {
    if !entry.is_file {
        return false;
    }
    let Some(ext) = entry.path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    ext.eq_ignore_ascii_case("mp3")
        || ext.eq_ignore_ascii_case("flac")
        || ext.eq_ignore_ascii_case("wav")
        || ext.eq_ignore_ascii_case("aac")
        || ext.eq_ignore_ascii_case("ogg")
        || ext.eq_ignore_ascii_case("m4a")
        || ext.eq_ignore_ascii_case("opus")
        || ext.eq_ignore_ascii_case("vorbis")
}

struct ScanEntries {
    files: Vec<FsNode>,
    skipped: Vec<PathBuf>,
    cues: Vec<PathBuf>,
    external_cover_directories: HashSet<PathBuf>,
}

/// Read every `.runeignore` found in the walk and parse it as rules scoped to
/// the directory holding the file. A file that cannot be read is logged and
/// skipped so one bad file never aborts the scan.
fn load_ignore_set(fsio: &FsIo, nodes: &[FsNode]) -> crate::ignore::IgnoreSet {
    let mut set = crate::ignore::IgnoreSet::new();
    for node in nodes {
        if !node.is_file || node.filename != crate::ignore::IGNORE_FILE_NAME {
            continue;
        }
        match fsio.read_to_string(&node.path) {
            Ok(content) => {
                if let Some(base) = node.path.parent() {
                    set.add_file(base.to_path_buf(), &content);
                }
            }
            Err(error) => {
                log::warn!("Failed to read {}: {error}", node.path.display());
            }
        }
    }
    set.sort_by_depth();
    set
}

fn scan_audio_files(
    fsio: &FsIo,
    root: &Path,
    cancel: Option<&CancellationToken>,
) -> Result<ScanEntries, fsio::FileIoError> {
    let walk = fsio.walk_dir(root, true, cancel)?;
    let ignore_set = load_ignore_set(fsio, &walk.nodes);
    let mut candidates = Vec::new();
    let mut cues = Vec::new();
    let mut external_cover_directories = HashSet::new();
    for node in walk.nodes {
        // Excluded paths are not `skipped`: `skipped` is for unreadable
        // non-Unicode paths that block cleanup, and excluded paths should
        // still allow cleanup.
        if !ignore_set.is_empty() && ignore_set.is_ignored(root, &node.path, node.is_dir) {
            continue;
        }
        if is_audio_file(&node) {
            candidates.push(node);
        } else if is_cue_file(&node) {
            cues.push(node.path);
        } else if crate::cover_art::resembles_external_cover(&node.filename)
            && let Some(directory) = node.path.parent()
        {
            external_cover_directories.insert(directory.to_path_buf());
        }
    }
    let albums: HashSet<_> = candidates
        .iter()
        .map(|entry| {
            crate::resolve::folder_layout(&entry.path, root)
                .0
                .to_owned()
        })
        .collect();

    // Treat files below an album's immediate SCANS directory as attachments.
    Ok(ScanEntries {
        files: candidates
            .into_iter()
            .filter(|entry| {
                !entry
                    .path
                    .ancestors()
                    .skip(1)
                    .take_while(|directory| *directory != root)
                    .any(|directory| {
                        directory
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| name.trim().eq_ignore_ascii_case("SCANS"))
                            && directory
                                .parent()
                                .is_some_and(|parent| albums.contains(parent))
                    })
            })
            .collect(),
        skipped: walk.skipped,
        cues,
        external_cover_directories,
    })
}

/// Recognize audio layout sidecars in a filesystem listing.
pub fn is_cue_file(node: &FsNode) -> bool {
    node.is_file
        && node
            .path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cue"))
}

pub struct AudioScanner {
    root_path: PathBuf,
    iterator: IntoIter<FsNode>,
    total: usize,
    skipped: Vec<PathBuf>,
    cues: Vec<PathBuf>,
    external_cover_directories: HashSet<PathBuf>,
    ended: bool,
}

impl AudioScanner {
    pub fn new<P: AsRef<Path>>(
        fsio: &FsIo,
        path: &P,
        cancel: Option<&CancellationToken>,
    ) -> Result<Self, fsio::FileIoError> {
        let root = path.as_ref();
        let ScanEntries {
            files,
            skipped,
            cues,
            external_cover_directories,
        } = scan_audio_files(fsio, root, cancel)?;
        Ok(AudioScanner {
            root_path: root.to_path_buf(),
            total: files.len(),
            iterator: files.into_iter(),
            skipped,
            cues,
            external_cover_directories,
            ended: false,
        })
    }

    /// Audio files the walk enumerated, known before the first batch is read.
    pub fn total(&self) -> usize {
        self.total
    }

    /// Entries under the root that cannot be scanned because their path is not
    /// valid Unicode. A skipped directory stands for everything inside it.
    pub fn skipped(&self) -> &[PathBuf] {
        &self.skipped
    }

    /// Sidecar paths found during the same walk as the audio files.
    pub fn take_cue_files(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.cues)
    }

    /// Directories with possible external covers from the same filesystem walk.
    pub fn take_external_cover_directories(&mut self) -> HashSet<PathBuf> {
        std::mem::take(&mut self.external_cover_directories)
    }

    pub fn read_files(&mut self, count: usize) -> Vec<FsNode> {
        let remaining = self.iterator.len();
        let mut files = Vec::with_capacity(count.min(remaining));
        for _ in 0..count {
            if let Some(file) = self.iterator.next() {
                files.push(file);
            } else {
                self.ended = true;
                break;
            }
        }
        files
    }

    pub fn has_ended(&self) -> bool {
        self.ended
    }

    pub fn root_path(&self) -> &Path {
        &self.root_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEST_DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// A fresh temporary library directory, removed when the guard drops.
    struct TestLibrary {
        root: PathBuf,
    }

    impl TestLibrary {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "rune-scanner-ignore-test-{}-{}-{unique}",
                std::process::id(),
                TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).expect("create temp library");
            TestLibrary { root }
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let path = self.root.join(rel);
            fs::create_dir_all(path.parent().expect("file has a parent directory"))
                .expect("create parent directories");
            fs::write(&path, content).expect("write file");
            path
        }

        /// Relative paths of the audio files the scanner yields, sorted.
        fn scanned_audio(&self) -> Vec<String> {
            let fsio = FsIo::new();
            let mut scanner = AudioScanner::new(&fsio, &self.root, None).expect("scan library");
            let files = scanner.read_files(usize::MAX);
            let mut names: Vec<String> = files
                .iter()
                .map(|file| {
                    file.path
                        .strip_prefix(&self.root)
                        .expect("file under root")
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            names.sort();
            names
        }

        fn scan(&self) -> AudioScanner {
            let fsio = FsIo::new();
            AudioScanner::new(&fsio, &self.root, None).expect("scan library")
        }
    }

    impl Drop for TestLibrary {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn total_counts_every_audio_file_before_the_first_batch() {
        let library = TestLibrary::new();
        library.write("Album/one.flac", "audio");
        library.write("Album/two.mp3", "audio");
        library.write("Album/notes.txt", "text");

        let mut scanner = library.scan();
        assert_eq!(scanner.total(), 2);
        assert_eq!(scanner.read_files(1).len(), 1);
        assert_eq!(scanner.total(), 2);
    }

    #[test]
    fn runeignore_excludes_audio_cues_and_cover_directories() {
        let library = TestLibrary::new();
        library.write(".runeignore", "drafts/\n*.cue\n");
        library.write("Album/song.flac", "audio");
        library.write("Album/notes.cue", "cue");
        library.write("Album/cover.jpg", "cover");
        library.write("drafts/bonus.flac", "audio");
        library.write("drafts/cover.jpg", "cover");

        let mut scanner = library.scan();
        assert_eq!(scanner.read_files(usize::MAX).len(), 1);
        assert_eq!(library.scanned_audio(), vec!["Album/song.flac"]);
        // The ignored cue is filtered out.
        assert!(scanner.take_cue_files().is_empty());
        // The ignored folder does not become an external cover directory.
        let covers = scanner.take_external_cover_directories();
        assert_eq!(covers.len(), 1);
        assert!(covers.contains(&library.root.join("Album")));
        // Excluded paths are not `skipped`, so cleanup can still run.
        assert!(scanner.skipped().is_empty());
    }

    #[test]
    fn nested_runeignore_overrides_the_root_one() {
        let library = TestLibrary::new();
        library.write(".runeignore", "*.flac\n");
        library.write("Sub/.runeignore", "!keep.flac\n");
        library.write("Top.flac", "audio");
        library.write("Sub/keep.flac", "audio");
        library.write("Sub/drop.flac", "audio");

        assert_eq!(library.scanned_audio(), vec!["Sub/keep.flac"]);
    }

    #[test]
    fn anchored_pattern_only_applies_at_its_own_directory() {
        let library = TestLibrary::new();
        library.write(".runeignore", "/root-only.flac\n");
        library.write("root-only.flac", "audio");
        library.write("Sub/root-only.flac", "audio");

        assert_eq!(library.scanned_audio(), vec!["Sub/root-only.flac"]);
    }

    #[test]
    fn negation_cannot_re_include_inside_an_ignored_directory() {
        let library = TestLibrary::new();
        library.write(".runeignore", "archive/\n!keep.flac\n");
        library.write("archive/keep.flac", "audio");
        library.write("archive/other.flac", "audio");
        library.write("keep.flac", "audio");

        assert_eq!(library.scanned_audio(), vec!["keep.flac"]);
    }

    #[test]
    fn unreadable_runeignore_is_logged_and_skipped() {
        let library = TestLibrary::new();
        library.write("song.flac", "audio");
        // A `.runeignore` node whose file no longer exists cannot be read.
        let missing = library.root.join(".runeignore");
        let nodes = vec![FsNode {
            filename: crate::ignore::IGNORE_FILE_NAME.to_string(),
            path: missing,
            raw_path: String::new(),
            is_dir: false,
            is_file: true,
            size: 0,
            modified_time: None,
            change_token: None,
        }];
        let fsio = FsIo::new();
        let set = load_ignore_set(&fsio, &nodes);
        assert!(set.is_empty());
        // The scan still works with no rules loaded.
        assert_eq!(library.scanned_audio(), vec!["song.flac"]);
    }

    #[test]
    fn scan_without_runeignore_is_unchanged() {
        let library = TestLibrary::new();
        library.write("Album/song.flac", "audio");
        library.write("Album/notes.cue", "cue");
        library.write("Album/cover.jpg", "cover");

        let mut scanner = library.scan();
        assert_eq!(scanner.read_files(usize::MAX).len(), 1);
        assert_eq!(
            scanner.take_cue_files(),
            vec![library.root.join("Album/notes.cue")]
        );
        assert!(
            scanner
                .take_external_cover_directories()
                .contains(&library.root.join("Album"))
        );
        assert!(scanner.skipped().is_empty());
    }

    #[test]
    fn a_cancelled_walk_cannot_produce_a_scanner() {
        let library = TestLibrary::new();
        library.write("Album/song.flac", "audio");
        let fsio = FsIo::new();
        let token = CancellationToken::new();
        token.cancel();
        let scanner = AudioScanner::new(&fsio, &library.root, Some(&token));
        assert!(matches!(scanner, Err(fsio::FileIoError::Cancelled)));
    }
}
