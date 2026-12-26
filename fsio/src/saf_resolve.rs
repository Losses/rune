use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};
use std::time::{Duration, Instant};

use super::FileIoError;

pub(crate) const PARENT_CHILDREN_CACHE_MAX_ENTRIES: usize = 64;
pub(crate) const PARENT_CHILDREN_CACHE_TTL: Duration = Duration::from_secs(10);

struct CachedParentChildren {
    names: HashSet<String>,
    inserted_at: Instant,
}

/// Bounded, short-TTL in-memory cache of child filenames per parent directory.
/// Used to serve negative sibling/sidecar lookups without re-enumerating SAF
/// directories over Binder IPC.
pub(crate) struct ParentChildrenCache {
    entries: HashMap<String, CachedParentChildren>,
    max_entries: usize,
    ttl: Duration,
}

impl ParentChildrenCache {
    pub fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries,
            ttl,
        }
    }

    pub fn default_bounded() -> Self {
        Self::new(PARENT_CHILDREN_CACHE_MAX_ENTRIES, PARENT_CHILDREN_CACHE_TTL)
    }

    pub fn get_fresh(&mut self, parent: &str, now: Instant) -> Option<&HashSet<String>> {
        let is_fresh = self
            .entries
            .get(parent)
            .is_some_and(|entry| now.saturating_duration_since(entry.inserted_at) < self.ttl);
        if !is_fresh {
            self.entries.remove(parent);
            return None;
        }
        self.entries.get(parent).map(|entry| &entry.names)
    }

    /// Returns `true` only when `parent` has a fresh cached listing and none of
    /// `candidates` are present in it (a guaranteed negative hit).
    pub fn lookup_missing_all(&mut self, parent: &str, candidates: &[&str], now: Instant) -> bool {
        let Some(names) = self.get_fresh(parent, now) else {
            return false;
        };
        candidates.iter().all(|name| !names.contains(*name))
    }

    pub fn insert(&mut self, parent: impl Into<String>, names: HashSet<String>, now: Instant) {
        if self.max_entries == 0 {
            return;
        }
        let parent = parent.into();
        if !self.entries.contains_key(&parent) && self.entries.len() >= self.max_entries {
            self.entries
                .retain(|_, entry| now.saturating_duration_since(entry.inserted_at) < self.ttl);
            if self.entries.len() >= self.max_entries {
                if let Some(oldest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.inserted_at)
                    .map(|(key, _)| key.clone())
                {
                    self.entries.remove(&oldest_key);
                }
            }
        }
        self.entries.insert(
            parent,
            CachedParentChildren {
                names,
                inserted_at: now,
            },
        );
    }

    pub fn invalidate(&mut self, parent: &str) {
        self.entries.remove(parent);
    }

    pub fn invalidate_subtree(&mut self, path: &str) {
        if path.is_empty() {
            self.entries.clear();
            return;
        }
        let prefix = format!("{path}/");
        self.entries
            .retain(|key, _| key != path && !key.starts_with(&prefix));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

pub(crate) fn parent_names_from_rows(rows: &[SafRow]) -> HashSet<String> {
    rows.iter().map(|row| row.filename.clone()).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SafQuery {
    Root,
    Children,
}

#[derive(Clone)]
pub(crate) struct SafRow {
    pub document_id: String,
    pub filename: String,
    pub size: usize,
    pub is_dir: bool,
    pub last_modified: Option<u64>,
}

#[derive(Clone, Debug)]
pub(crate) struct SafDocument {
    pub url: String,
    pub filename: String,
    pub size: usize,
    pub is_dir: bool,
    pub last_modified: Option<u64>,
}

pub(crate) trait SafSource {
    fn list(&mut self, url: &str, target: SafQuery) -> Result<Vec<SafRow>, FileIoError>;
    fn document_uri(&mut self, url: &str, document_id: &str) -> Result<String, FileIoError>;
    fn create_file(&mut self, parent_url: &str, name: &str) -> Result<SafDocument, FileIoError>;
    fn create_directory(
        &mut self,
        parent_url: &str,
        name: &str,
    ) -> Result<SafDocument, FileIoError>;
}

/// Walks path components against provider listings. Listings are memoized for
/// the lifetime of this resolver only, so a later operation always sees the
/// provider's current state.
pub(crate) struct SafResolver<'a, S: SafSource> {
    source: &'a mut S,
    root_uri: &'a str,
    root: Option<SafDocument>,
    listings: HashMap<(SafQuery, String), Vec<SafRow>>,
}

impl<'a, S: SafSource> SafResolver<'a, S> {
    pub fn new(source: &'a mut S, root_uri: &'a str) -> Self {
        Self {
            source,
            root_uri,
            root: None,
            listings: HashMap::new(),
        }
    }

    pub fn resolve(
        &mut self,
        path: &Path,
        create_if_not_exist: bool,
    ) -> Result<SafDocument, FileIoError> {
        let mut current = self.root_document()?;
        for component in path.components() {
            let name = match component {
                Component::Normal(name) => name.to_str().ok_or(FileIoError::InvalidPath)?,
                _ => continue,
            };
            let found = self.child_row(&current.url, name)?;
            current = match found {
                Some(row) => {
                    let url = self.source.document_uri(&current.url, &row.document_id)?;
                    SafDocument {
                        url,
                        filename: row.filename,
                        size: row.size,
                        is_dir: row.is_dir,
                        last_modified: row.last_modified,
                    }
                }
                None => {
                    if !create_if_not_exist {
                        return Err(FileIoError::PathNotFound(path.display().to_string()));
                    }
                    let document = if Path::new(name).extension().is_some() {
                        self.source.create_file(&current.url, name)?
                    } else {
                        self.source.create_directory(&current.url, name)?
                    };
                    // The memoized listing predates the new entry, so a second
                    // lookup of the same path must ask the provider again.
                    self.listings
                        .remove(&(SafQuery::Children, current.url.clone()));
                    document
                }
            };
        }
        Ok(current)
    }

    /// Resolve every existing sibling `name` inside `parent` using a single
    /// parent listing memoized by this resolver. Preserves input order.
    #[cfg(test)]
    pub fn resolve_existing_siblings(
        &mut self,
        parent: &Path,
        names: &[&str],
    ) -> Result<Vec<(String, SafDocument)>, FileIoError> {
        let (found, _) = self.resolve_existing_siblings_with_parent(parent, names)?;
        Ok(found)
    }

    /// Resolve every existing sibling `name` inside `parent` using a single
    /// parent listing memoized by this resolver, and also return the full set
    /// of child filenames from that listing so callers can populate a short-TTL
    /// negative lookup cache without issuing another query.
    #[allow(clippy::type_complexity)]
    pub fn resolve_existing_siblings_with_parent(
        &mut self,
        parent: &Path,
        names: &[&str],
    ) -> Result<(Vec<(String, SafDocument)>, Option<HashSet<String>>), FileIoError> {
        if names.is_empty() {
            return Ok((Vec::new(), None));
        }
        let parent_doc = match self.resolve(parent, false) {
            Ok(doc) => doc,
            Err(FileIoError::PathNotFound(_)) => return Ok((Vec::new(), None)),
            Err(err) => return Err(err),
        };
        let mut found = Vec::new();
        for name in names {
            if let Some(row) = self.child_row(&parent_doc.url, name)? {
                let url = self
                    .source
                    .document_uri(&parent_doc.url, &row.document_id)?;
                found.push((
                    (*name).to_string(),
                    SafDocument {
                        url,
                        filename: row.filename,
                        size: row.size,
                        is_dir: row.is_dir,
                        last_modified: row.last_modified,
                    },
                ));
            }
        }
        let key = (SafQuery::Children, parent_doc.url);
        let child_names = self
            .listings
            .get(&key)
            .map(|rows| parent_names_from_rows(rows));
        Ok((found, child_names))
    }

    pub fn root_url(&self) -> Option<&str> {
        self.root.as_ref().map(|root| root.url.as_str())
    }

    fn root_document(&mut self) -> Result<SafDocument, FileIoError> {
        if let Some(root) = &self.root {
            return Ok(root.clone());
        }
        let root = self.fetch_root()?;
        self.root = Some(root.clone());
        Ok(root)
    }

    fn fetch_root(&mut self) -> Result<SafDocument, FileIoError> {
        let mut rows = self.source.list(self.root_uri, SafQuery::Root)?;
        match rows.len() {
            0 => Err(FileIoError::DocumentRootUnavailable(
                "root document is missing".into(),
            )),
            1 if rows[0].is_dir => {
                let row = rows.remove(0);
                let url = self.source.document_uri(self.root_uri, &row.document_id)?;
                Ok(SafDocument {
                    url,
                    filename: row.filename,
                    size: row.size,
                    is_dir: row.is_dir,
                    last_modified: row.last_modified,
                })
            }
            _ => Err(FileIoError::DocumentListingIncomplete(
                "expected one root directory".into(),
            )),
        }
    }

    fn child_row(&mut self, parent_url: &str, name: &str) -> Result<Option<SafRow>, FileIoError> {
        let key = (SafQuery::Children, parent_url.to_string());
        if !self.listings.contains_key(&key) {
            let rows = self
                .source
                .list(parent_url, SafQuery::Children)
                .map_err(|error| self.check_root_after_listing_error(error))?;
            self.listings.insert(key.clone(), rows);
        }
        Ok(self.listings[&key]
            .iter()
            .find(|row| row.filename == name)
            .cloned())
    }

    /// A failed child query may be the first access after revocation. Only a
    /// separate root query can turn that failure into a request to reselect it,
    /// so the probe must bypass the memoized root.
    fn check_root_after_listing_error(&mut self, error: FileIoError) -> FileIoError {
        if matches!(error, FileIoError::DocumentListingIncomplete(_)) {
            if let Err(root_error) = self.fetch_root() {
                return root_error;
            }
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::{
        FileIoError, ParentChildrenCache, SafDocument, SafQuery, SafResolver, SafRow, SafSource,
    };

    const ROOT_URI: &str = "content://fake/tree/root";

    fn document_url(id: &str) -> String {
        format!("content://fake/document/{id}")
    }

    struct FakeEntry {
        id: String,
        filename: String,
        size: usize,
        is_dir: bool,
    }

    impl FakeEntry {
        fn file(id: &str, filename: &str, size: usize) -> Self {
            Self {
                id: id.into(),
                filename: filename.into(),
                size,
                is_dir: false,
            }
        }

        fn dir(id: &str, filename: &str) -> Self {
            Self {
                id: id.into(),
                filename: filename.into(),
                size: 0,
                is_dir: true,
            }
        }
    }

    struct FakeSource {
        root: Vec<FakeEntry>,
        children: HashMap<String, Vec<FakeEntry>>,
        listings: HashMap<(String, SafQuery), usize>,
        uri_builds: usize,
        created: Vec<(String, String, bool)>,
        fail_listing: Option<String>,
        root_queries_before_failure: Option<usize>,
    }

    impl FakeSource {
        fn library(track_count: usize) -> Self {
            let mut root_children: Vec<FakeEntry> = (0..track_count)
                .map(|index| {
                    FakeEntry::file(
                        &format!("track-{index}"),
                        &format!("track-{index:03}.flac"),
                        1024,
                    )
                })
                .collect();
            root_children.push(FakeEntry::dir("rune", ".rune"));
            let mut children = HashMap::new();
            children.insert(document_url("root"), root_children);
            children.insert(
                document_url("rune"),
                vec![FakeEntry::file("fsdb", ".android-fs.db", 4096)],
            );
            Self {
                root: vec![FakeEntry::dir("root", "RuneTest")],
                children,
                listings: HashMap::new(),
                uri_builds: 0,
                created: Vec::new(),
                fail_listing: None,
                root_queries_before_failure: None,
            }
        }

        fn listing_count(&self, url: &str, target: SafQuery) -> usize {
            self.listings
                .get(&(url.to_string(), target))
                .copied()
                .unwrap_or(0)
        }
    }

    impl SafSource for FakeSource {
        fn list(&mut self, url: &str, target: SafQuery) -> Result<Vec<SafRow>, FileIoError> {
            *self.listings.entry((url.to_string(), target)).or_insert(0) += 1;
            if target == SafQuery::Root {
                if let Some(limit) = self.root_queries_before_failure {
                    if self.listing_count(url, SafQuery::Root) > limit {
                        return Err(FileIoError::DocumentRootUnavailable(
                            "query root document: SecurityException".into(),
                        ));
                    }
                }
            }
            if self.fail_listing.as_deref() == Some(url) && target == SafQuery::Children {
                return Err(FileIoError::DocumentListingIncomplete(
                    "list documents: SecurityException".into(),
                ));
            }
            let entries = match target {
                SafQuery::Root => &self.root,
                SafQuery::Children => self.children.get(url).expect("unknown parent"),
            };
            Ok(entries
                .iter()
                .map(|entry| SafRow {
                    document_id: entry.id.clone(),
                    filename: entry.filename.clone(),
                    size: entry.size,
                    is_dir: entry.is_dir,
                    last_modified: None,
                })
                .collect())
        }

        fn document_uri(&mut self, _url: &str, document_id: &str) -> Result<String, FileIoError> {
            self.uri_builds += 1;
            Ok(document_url(document_id))
        }

        fn create_file(
            &mut self,
            parent_url: &str,
            name: &str,
        ) -> Result<SafDocument, FileIoError> {
            self.created
                .push((parent_url.to_string(), name.to_string(), false));
            Ok(self.new_document(parent_url, name, false))
        }

        fn create_directory(
            &mut self,
            parent_url: &str,
            name: &str,
        ) -> Result<SafDocument, FileIoError> {
            self.created
                .push((parent_url.to_string(), name.to_string(), true));
            Ok(self.new_document(parent_url, name, true))
        }
    }

    impl FakeSource {
        fn new_document(&mut self, parent_url: &str, name: &str, is_dir: bool) -> SafDocument {
            let id = format!("created-{name}");
            let url = document_url(&id);
            self.children.insert(url.clone(), Vec::new());
            self.children
                .get_mut(parent_url)
                .expect("unknown parent")
                .push(FakeEntry {
                    id,
                    filename: name.to_string(),
                    size: 0,
                    is_dir,
                });
            SafDocument {
                url,
                filename: name.to_string(),
                size: 0,
                is_dir,
                last_modified: None,
            }
        }
    }

    #[test]
    fn sibling_lookups_list_each_parent_once() {
        let mut source = FakeSource::library(400);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let first = resolver.resolve(Path::new(".rune/.0.db"), false);
        let second = resolver.resolve(Path::new(".rune/.redirect"), false);
        assert!(matches!(first, Err(FileIoError::PathNotFound(_))));
        assert!(matches!(second, Err(FileIoError::PathNotFound(_))));

        assert_eq!(source.listing_count(ROOT_URI, SafQuery::Root), 1);
        assert_eq!(
            source.listing_count(&document_url("root"), SafQuery::Children),
            1
        );
        assert_eq!(
            source.listing_count(&document_url("rune"), SafQuery::Children),
            1
        );
        // The root document plus .rune once per resolution; no URI is built
        // for the 400 tracks or the two missing siblings.
        assert_eq!(source.uri_builds, 3);
    }

    #[test]
    fn positive_lookup_resolves_the_matching_row() {
        let mut source = FakeSource::library(400);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let document = resolver
            .resolve(Path::new(".rune/.android-fs.db"), false)
            .unwrap();
        assert_eq!(document.url, document_url("fsdb"));
        assert_eq!(document.filename, ".android-fs.db");
        assert_eq!(document.size, 4096);
        assert!(!document.is_dir);
        assert_eq!(source.uri_builds, 3);
    }

    #[test]
    fn create_if_not_exist_creates_missing_file_and_directory() {
        let mut source = FakeSource::library(0);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let file = resolver.resolve(Path::new("fresh/new.db"), true).unwrap();
        let db = resolver.resolve(Path::new(".rune/.0.db"), true).unwrap();
        assert_eq!(file.url, document_url("created-new.db"));
        assert!(!file.is_dir);
        assert_eq!(db.url, document_url("created-.0.db"));
        assert_eq!(
            source.created,
            vec![
                (document_url("root"), "fresh".to_string(), true),
                (document_url("created-fresh"), "new.db".to_string(), false),
                (document_url("rune"), ".0.db".to_string(), false),
            ]
        );
    }

    #[test]
    fn a_created_entry_is_visible_to_the_next_lookup_in_the_same_session() {
        let mut source = FakeSource::library(0);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let first = resolver.resolve(Path::new(".rune/.0.db"), true).unwrap();
        let second = resolver.resolve(Path::new(".rune/.0.db"), true).unwrap();
        assert_eq!(first.url, second.url);
        assert_eq!(source.created.len(), 1);
    }

    #[test]
    fn listing_failure_probes_the_root_for_revocation() {
        let mut source = FakeSource::library(0);
        source.fail_listing = Some(document_url("rune"));
        source.root_queries_before_failure = Some(1);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let error = resolver
            .resolve(Path::new(".rune/.0.db"), false)
            .unwrap_err();
        assert!(matches!(error, FileIoError::DocumentRootUnavailable(_)));
        assert_eq!(source.listing_count(ROOT_URI, SafQuery::Root), 2);
    }

    #[test]
    fn listing_failure_keeps_its_error_when_the_root_responds() {
        let mut source = FakeSource::library(0);
        source.fail_listing = Some(document_url("rune"));
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let error = resolver
            .resolve(Path::new(".rune/.0.db"), false)
            .unwrap_err();
        assert!(matches!(error, FileIoError::DocumentListingIncomplete(_)));
        assert_eq!(source.listing_count(ROOT_URI, SafQuery::Root), 2);
    }

    #[test]
    fn multi_component_path_resolves_each_component() {
        let mut source = FakeSource::library(0);
        source
            .children
            .get_mut(&document_url("root"))
            .unwrap()
            .push(FakeEntry::dir("a", "a"));
        source
            .children
            .insert(document_url("a"), vec![FakeEntry::dir("b", "b")]);
        source
            .children
            .insert(document_url("b"), vec![FakeEntry::file("c", "c.db", 7)]);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let document = resolver.resolve(Path::new("a/b/c.db"), false).unwrap();
        assert_eq!(document.url, document_url("c"));
        assert_eq!(document.size, 7);
        for parent in ["root", "a", "b"] {
            assert_eq!(
                source.listing_count(&document_url(parent), SafQuery::Children),
                1
            );
        }
        assert_eq!(source.uri_builds, 4);
    }

    #[test]
    fn empty_path_resolves_to_the_root() {
        let mut source = FakeSource::library(0);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let document = resolver.resolve(Path::new(""), false).unwrap();
        assert_eq!(document.url, document_url("root"));
        assert!(document.is_dir);
    }

    #[test]
    fn create_failure_preserves_specific_saf_diagnostic() {
        struct FailingCreateSource {
            inner: FakeSource,
        }

        impl SafSource for FailingCreateSource {
            fn list(&mut self, url: &str, target: SafQuery) -> Result<Vec<SafRow>, FileIoError> {
                self.inner.list(url, target)
            }

            fn document_uri(
                &mut self,
                url: &str,
                document_id: &str,
            ) -> Result<String, FileIoError> {
                self.inner.document_uri(url, document_id)
            }

            fn create_file(
                &mut self,
                _parent_url: &str,
                _name: &str,
            ) -> Result<SafDocument, FileIoError> {
                Err(FileIoError::Saf(
                    "create document: SecurityException".into(),
                ))
            }

            fn create_directory(
                &mut self,
                _parent_url: &str,
                _name: &str,
            ) -> Result<SafDocument, FileIoError> {
                Err(FileIoError::Saf(
                    "create directory: IllegalArgumentException".into(),
                ))
            }
        }

        let mut source = FailingCreateSource {
            inner: FakeSource::library(0),
        };
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);

        let dir_err = resolver
            .resolve(Path::new("fresh/new.db"), true)
            .unwrap_err();
        assert!(
            matches!(dir_err, FileIoError::Saf(ref msg) if msg == "create directory: IllegalArgumentException"),
            "unexpected directory error: {dir_err:?}"
        );

        let file_err = resolver
            .resolve(Path::new(".rune/.0.db"), true)
            .unwrap_err();
        assert!(
            matches!(file_err, FileIoError::Saf(ref msg) if msg == "create document: SecurityException"),
            "unexpected file error: {file_err:?}"
        );
    }

    #[test]
    fn resolve_existing_siblings_lists_parent_once_when_all_missing() {
        let mut source = FakeSource::library(50);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let names = [
            "track-000.ttml",
            "track-000.lrc",
            "track-000.lrcx",
            "track-000.vtt",
            "track-000.srt",
        ];
        let found = resolver
            .resolve_existing_siblings(Path::new(""), &names)
            .unwrap();
        assert!(found.is_empty());
        assert_eq!(source.listing_count(ROOT_URI, SafQuery::Root), 1);
        assert_eq!(
            source.listing_count(&document_url("root"), SafQuery::Children),
            1
        );
        // Only the root document URI itself is built; zero URIs built for missing siblings.
        assert_eq!(source.uri_builds, 1);
    }

    #[test]
    fn resolve_existing_siblings_preserves_candidate_priority_order() {
        let mut source = FakeSource::library(0);
        let children = source.children.get_mut(&document_url("root")).unwrap();
        children.push(FakeEntry::file("s-srt", "song.srt", 10));
        children.push(FakeEntry::file("s-lrc", "song.lrc", 20));
        children.push(FakeEntry::file("s-ttml", "song.ttml", 30));

        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let names = ["song.ttml", "song.lrc", "song.lrcx", "song.vtt", "song.srt"];
        let found = resolver
            .resolve_existing_siblings(Path::new(""), &names)
            .unwrap();
        let found_names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(found_names, vec!["song.ttml", "song.lrc", "song.srt"]);
        assert_eq!(source.listing_count(ROOT_URI, SafQuery::Root), 1);
        assert_eq!(
            source.listing_count(&document_url("root"), SafQuery::Children),
            1
        );
        // 1 for root + 3 for matched siblings.
        assert_eq!(source.uri_builds, 4);
    }

    #[test]
    fn resolve_existing_siblings_missing_parent_returns_empty() {
        let mut source = FakeSource::library(0);
        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let found = resolver
            .resolve_existing_siblings(Path::new("no-such-album"), &["song.lrc"])
            .unwrap();
        assert!(found.is_empty());
        assert_eq!(source.listing_count(ROOT_URI, SafQuery::Root), 1);
        assert_eq!(
            source.listing_count(&document_url("root"), SafQuery::Children),
            1
        );
    }

    #[test]
    fn resolve_existing_siblings_with_parent_returns_root_url_and_child_names() {
        let mut source = FakeSource::library(0);
        let children = source.children.get_mut(&document_url("root")).unwrap();
        children.push(FakeEntry::file("t1", "01.m4a", 100));
        children.push(FakeEntry::file("t2", "02.m4a", 100));
        children.push(FakeEntry::file("l1", "01.lrc", 20));

        let mut resolver = SafResolver::new(&mut source, ROOT_URI);
        let (found, names_opt) = resolver
            .resolve_existing_siblings_with_parent(Path::new(""), &["02.lrc", "02.ttml"])
            .unwrap();
        assert!(found.is_empty());
        assert_eq!(resolver.root_url(), Some(document_url("root").as_str()));
        let names = names_opt.expect("root child names should be populated");
        assert!(names.contains("01.m4a"));
        assert!(names.contains("02.m4a"));
        assert!(names.contains("01.lrc"));
        assert!(!names.contains("02.lrc"));
    }

    #[test]
    fn parent_children_cache_serves_negative_hits_until_ttl_or_invalidation() {
        let t0 = Instant::now();
        let mut cache = ParentChildrenCache::new(4, Duration::from_secs(10));
        let names: HashSet<String> = ["01.m4a", "02.m4a", "01.lrc"]
            .into_iter()
            .map(String::from)
            .collect();
        cache.insert("", names, t0);

        // Fresh negative hit: neither candidate exists in the cached listing.
        assert!(cache.lookup_missing_all("", &["02.lrc", "02.ttml"], t0 + Duration::from_secs(5)));
        // Candidate exists in the cached listing -> must NOT report missing-all.
        assert!(!cache.lookup_missing_all("", &["01.lrc", "01.ttml"], t0 + Duration::from_secs(5)));
        // Unknown parent -> miss.
        assert!(!cache.lookup_missing_all("other", &["02.lrc"], t0 + Duration::from_secs(5)));
        // Expired TTL -> miss and evicted.
        assert!(!cache.lookup_missing_all("", &["02.lrc"], t0 + Duration::from_secs(10)));
        assert_eq!(cache.len(), 0);

        // Invalidation clears the affected parent immediately.
        cache.insert("album/a", HashSet::from(["song.m4a".to_string()]), t0);
        assert!(cache.lookup_missing_all("album/a", &["song.lrc"], t0));
        cache.invalidate("album/a");
        assert!(!cache.lookup_missing_all("album/a", &["song.lrc"], t0));
    }

    #[test]
    fn parent_children_cache_bounds_entries_and_invalidates_subtree() {
        let t0 = Instant::now();
        let mut cache = ParentChildrenCache::new(2, Duration::from_secs(10));
        cache.insert("a", HashSet::from(["1.m4a".to_string()]), t0);
        cache.insert(
            "a/sub",
            HashSet::from(["2.m4a".to_string()]),
            t0 + Duration::from_secs(1),
        );
        // Inserting a third entry evicts the oldest ("a").
        cache.insert(
            "b",
            HashSet::from(["3.m4a".to_string()]),
            t0 + Duration::from_secs(2),
        );
        assert_eq!(cache.len(), 2);
        assert!(!cache.lookup_missing_all("a", &["1.lrc"], t0 + Duration::from_secs(2)));
        assert!(cache.lookup_missing_all("a/sub", &["2.lrc"], t0 + Duration::from_secs(2)));
        assert!(cache.lookup_missing_all("b", &["3.lrc"], t0 + Duration::from_secs(2)));

        // Subtree invalidation on "a" removes "a/sub" without touching "b".
        cache.invalidate_subtree("a");
        assert_eq!(cache.len(), 1);
        assert!(!cache.lookup_missing_all("a/sub", &["2.lrc"], t0 + Duration::from_secs(2)));
        assert!(cache.lookup_missing_all("b", &["3.lrc"], t0 + Duration::from_secs(2)));
    }
}
