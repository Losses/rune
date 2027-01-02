//! Japanese words and their readings, resolved from an external directory, an app bundle
//! directory, or the embedded IPADIC dictionary built into Lindera.

use std::{
    borrow::Cow,
    env,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, PoisonError, RwLock},
};

#[cfg(feature = "embed-ipadic")]
use lindera::dictionary::load_dictionary;
use lindera::{dictionary::load_fs_dictionary, mode::Mode, segmenter::Segmenter};

/// Which detail of a word says what kind of name it is, and the value a surname has there.
const NAME_KIND: usize = 3;
const SURNAME: &str = "姓";
/// Which detail of a word is its reading, in katakana.
const READING: usize = 7;

/// Where the active Japanese IPADIC dictionary was loaded from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DictionarySource {
    /// Loaded from an external directory supplied by the asset store.
    External(PathBuf),
    /// Loaded from the application bundle's resources directory.
    Bundled(PathBuf),
    /// Loaded from the compile-time embedded dictionary (`embed-ipadic` feature).
    Embedded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Word {
    pub surface: String,
    pub reading: Option<String>,
    pub surname: bool,
}

struct SegmenterState {
    segmenter: Option<Arc<Segmenter>>,
    source: Option<DictionarySource>,
    external_dir: Option<PathBuf>,
    bundled_dir_override: Option<PathBuf>,
    embedded_enabled: bool,
    generation: u64,
    loaded_generation: Option<u64>,
}

impl Default for SegmenterState {
    fn default() -> Self {
        Self {
            segmenter: None,
            source: None,
            external_dir: None,
            bundled_dir_override: None,
            embedded_enabled: true,
            generation: 0,
            loaded_generation: None,
        }
    }
}

static SEGMENTER: LazyLock<RwLock<SegmenterState>> = LazyLock::new(Default::default);

/// Configure the Tier 1 external IPADIC dictionary directory (for example from `AssetStore`).
///
/// Clears the cached segmenter generation so the next lookup or [`reload_dictionary`] call picks
/// up the new directory immediately without restarting the process.
pub fn set_external_dictionary_dir(dir: Option<PathBuf>) {
    let mut state = SEGMENTER.write().unwrap_or_else(PoisonError::into_inner);
    state.external_dir = dir;
    state.generation = state.generation.wrapping_add(1);
    state.loaded_generation = None;
    state.segmenter = None;
    state.source = None;
}

/// Reload the Japanese dictionary across the fallback chain (External -> Bundled -> Embedded).
///
/// Disk I/O executes outside the global lock, and a generation guard prevents stale loads from
/// overwriting newer configuration changes. Returns `true` if a dictionary is now active.
pub fn reload_dictionary() -> bool {
    let (gen_id, external_dir, bundled_override, embedded_enabled) = {
        let mut state = SEGMENTER.write().unwrap_or_else(PoisonError::into_inner);
        state.generation = state.generation.wrapping_add(1);
        (
            state.generation,
            state.external_dir.clone(),
            state.bundled_dir_override.clone(),
            state.embedded_enabled,
        )
    };
    let loaded = load_best_dictionary(
        external_dir.as_deref(),
        bundled_override.as_deref(),
        embedded_enabled,
    );
    let mut state = SEGMENTER.write().unwrap_or_else(PoisonError::into_inner);
    if state.generation == gen_id {
        match loaded {
            Some((segmenter, source)) => {
                state.segmenter = Some(segmenter);
                state.source = Some(source);
                state.loaded_generation = Some(gen_id);
                true
            }
            None => {
                // Never latch a failed lookup so newly materialized files recover naturally.
                state.segmenter = None;
                state.source = None;
                state.loaded_generation = None;
                false
            }
        }
    } else {
        state.segmenter.is_some()
    }
}

/// Validate that `dir` contains a loadable Lindera filesystem dictionary without mutating global
/// state.
pub fn validate_dictionary_dir(dir: &Path) -> Result<(), String> {
    load_fs_dictionary(dir)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Return the currently cached [`DictionarySource`] without triggering any filesystem I/O.
pub fn loaded_dictionary_source() -> Option<DictionarySource> {
    SEGMENTER
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .source
        .clone()
}

/// Return the current configuration generation of the Japanese dictionary.
///
/// Advances whenever [`set_external_dictionary_dir`] or [`reload_dictionary`] mutates dictionary
/// state so batch callers can detect mid-flight dictionary switches.
pub fn dictionary_generation() -> u64 {
    SEGMENTER
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .generation
}

/// Return `(current_rules_version, dictionary_generation)` captured together from the active
/// dictionary configuration without loading dictionary files into memory.
pub fn current_rules_version_and_generation() -> (i32, u64) {
    let (gen_id, loaded, external_dir, bundled_override, embedded_enabled) = {
        let state = SEGMENTER.read().unwrap_or_else(PoisonError::into_inner);
        (
            state.generation,
            state.source.clone(),
            state.external_dir.clone(),
            state.bundled_dir_override.clone(),
            state.embedded_enabled,
        )
    };
    let source = loaded
        .or_else(|| probe_dictionary_source_from(external_dir, bundled_override, embedded_enabled));
    (rules_version_for_source(source.as_ref()), gen_id)
}

/// Return the effective reading-rules version incorporating the active dictionary source from
/// [`probe_dictionary_source`] without loading dictionary files into memory.
///
/// - Embedded or bundled dictionaries return [`crate::RULES_VERSION`] (compatible with existing
///   databases).
/// - Missing dictionaries return `-crate::RULES_VERSION` so libraries scanned without a
///   dictionary are automatically marked outdated once a dictionary is installed.
/// - External directories hash `(RULES_VERSION, dir_path)` with FNV-1a into `[1000, i32::MAX]`.
pub fn current_rules_version() -> i32 {
    current_rules_version_and_generation().0
}

fn rules_version_for_source(source: Option<&DictionarySource>) -> i32 {
    use crate::RULES_VERSION;
    match source {
        Some(DictionarySource::Embedded | DictionarySource::Bundled(_)) => RULES_VERSION,
        None => -RULES_VERSION,
        Some(DictionarySource::External(dir)) => {
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for byte in RULES_VERSION.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            for byte in dir.to_string_lossy().as_bytes() {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            let span = u64::from((i32::MAX - 1000) as u32) + 1;
            1000 + (hash % span) as i32
        }
    }
}

/// Lightweight probe returning the dictionary source that would be used without parsing or
/// loading the ~45 MiB dictionary files into memory.
pub fn probe_dictionary_source() -> Option<DictionarySource> {
    let (loaded, external_dir, bundled_override, embedded_enabled) = {
        let state = SEGMENTER.read().unwrap_or_else(PoisonError::into_inner);
        (
            state.source.clone(),
            state.external_dir.clone(),
            state.bundled_dir_override.clone(),
            state.embedded_enabled,
        )
    };
    if loaded.is_some() {
        return loaded;
    }
    probe_dictionary_source_from(external_dir, bundled_override, embedded_enabled)
}

fn probe_dictionary_source_from(
    external_dir: Option<PathBuf>,
    bundled_override: Option<PathBuf>,
    embedded_enabled: bool,
) -> Option<DictionarySource> {
    if let Some(dir) = external_dir
        && dir_looks_like_dictionary(&dir)
    {
        return Some(DictionarySource::External(dir));
    }
    if let Some(dir) = bundled_override.or_else(default_bundled_dictionary_dir)
        && dir_looks_like_dictionary(&dir)
    {
        return Some(DictionarySource::Bundled(dir));
    }
    if embedded_enabled && cfg!(feature = "embed-ipadic") {
        return Some(DictionarySource::Embedded);
    }
    None
}

fn dir_looks_like_dictionary(dir: &Path) -> bool {
    const REQUIRED: [&str; 9] = [
        "metadata.json",
        "char_def.bin",
        "unk.bin",
        "matrix.mtx",
        "dict.trie",
        "dict.valsidx",
        "dict.vals",
        "dict.wordsidx",
        "dict.words",
    ];
    dir.is_dir() && REQUIRED.iter().all(|name| dir.join(name).is_file())
}

/// Returns `true` when a Japanese dictionary is currently loaded or loadable.
pub fn dictionary_available() -> bool {
    segmenter().is_some()
}

/// Returns the active [`DictionarySource`], triggering lazy loading if not yet loaded for the
/// current configuration generation.
pub fn active_dictionary_source() -> Option<DictionarySource> {
    let _ = segmenter();
    SEGMENTER
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .source
        .clone()
}

/// The words of `name`. Empty if the dictionary cannot be used, so callers fall back to
/// another spelling.
pub(crate) fn words(name: &str) -> Vec<Word> {
    let Some(segmenter) = segmenter() else {
        return Vec::new();
    };
    let name: String = name.chars().map(common_form).collect();
    let tokens = match segmenter.segment(Cow::Owned(name)) {
        Ok(tokens) => tokens,
        Err(error) => {
            log::warn!("Could not read a name with the Japanese dictionary: {error}");
            return Vec::new();
        }
    };
    tokens
        .into_iter()
        .map(|mut token| Word {
            surname: token.get_detail(NAME_KIND) == Some(SURNAME),
            reading: token
                .get_detail(READING)
                .filter(|reading| *reading != "*")
                .map(str::to_owned),
            surface: token.surface.into_owned(),
        })
        .collect()
}

/// Lazily resolve the segmenter for the current generation, performing dictionary I/O outside
/// the lock and never permanently latching a failed lookup across configuration changes.
fn segmenter() -> Option<Arc<Segmenter>> {
    let (gen_id, external_dir, bundled_override, embedded_enabled) = {
        let state = SEGMENTER.read().unwrap_or_else(PoisonError::into_inner);
        if state.loaded_generation == Some(state.generation) {
            return state.segmenter.clone();
        }
        (
            state.generation,
            state.external_dir.clone(),
            state.bundled_dir_override.clone(),
            state.embedded_enabled,
        )
    };

    let loaded = load_best_dictionary(
        external_dir.as_deref(),
        bundled_override.as_deref(),
        embedded_enabled,
    );

    let mut state = SEGMENTER.write().unwrap_or_else(PoisonError::into_inner);
    if state.generation == gen_id && state.loaded_generation != Some(gen_id) {
        match loaded {
            Some((segmenter, source)) => {
                state.segmenter = Some(Arc::clone(&segmenter));
                state.source = Some(source);
                state.loaded_generation = Some(gen_id);
                Some(segmenter)
            }
            None => {
                // Cache None only when no external/bundled override is configured and no default
                // bundle directory exists, avoiding repeated current_exe() probes and write-lock
                // contention on every lookup in dictionary-free builds. Any configured path that
                // might appear later stays unlatched so it recovers naturally.
                let can_cache_none = external_dir.is_none()
                    && bundled_override.is_none()
                    && default_bundled_dictionary_dir().is_none_or(|dir| !dir.is_dir());
                state.segmenter = None;
                state.source = None;
                state.loaded_generation = can_cache_none.then_some(gen_id);
                None
            }
        }
    } else {
        state.segmenter.clone()
    }
}

fn load_best_dictionary(
    external_dir: Option<&Path>,
    bundled_override: Option<&Path>,
    embedded_enabled: bool,
) -> Option<(Arc<Segmenter>, DictionarySource)> {
    // Tier 1: external directory managed by AssetStore.
    if let Some(dir) = external_dir {
        match load_fs_dictionary(dir) {
            Ok(dictionary) => {
                return Some((
                    Arc::new(Segmenter::new(Mode::Normal, dictionary, None)),
                    DictionarySource::External(dir.to_path_buf()),
                ));
            }
            Err(error) => {
                log::warn!(
                    "Could not load external Japanese dictionary at '{}': {error}",
                    dir.display()
                );
            }
        }
    }

    // Tier 2: app bundle resources directory (override or macOS bundle path).
    if let Some(dir) = bundled_override
        .map(Path::to_path_buf)
        .or_else(default_bundled_dictionary_dir)
        && dir.is_dir()
    {
        match load_fs_dictionary(&dir) {
            Ok(dictionary) => {
                return Some((
                    Arc::new(Segmenter::new(Mode::Normal, dictionary, None)),
                    DictionarySource::Bundled(dir),
                ));
            }
            Err(error) => {
                log::warn!(
                    "Could not load bundled Japanese dictionary at '{}': {error}",
                    dir.display()
                );
            }
        }
    }

    // Tier 3: compile-time embedded IPADIC dictionary.
    if embedded_enabled {
        #[cfg(feature = "embed-ipadic")]
        match load_dictionary("embedded://ipadic") {
            Ok(dictionary) => {
                return Some((
                    Arc::new(Segmenter::new(Mode::Normal, dictionary, None)),
                    DictionarySource::Embedded,
                ));
            }
            Err(error) => {
                log::error!("Could not load the embedded Japanese dictionary: {error}");
            }
        }
    }

    None
}

fn default_bundled_dictionary_dir() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?;
    Some(contents.join("Resources").join("ipadic"))
}

/// The dictionary lists names in the common form of these characters only.
fn common_form(c: char) -> char {
    match c {
        '髙' => '高',
        '﨑' => '崎',
        '𠮷' => '吉',
        '德' => '徳',
        _ => c,
    }
}

#[cfg(test)]
fn set_bundled_dictionary_dir_override(dir: Option<PathBuf>) {
    let mut state = SEGMENTER.write().unwrap_or_else(PoisonError::into_inner);
    state.bundled_dir_override = dir;
    state.generation = state.generation.wrapping_add(1);
    state.loaded_generation = None;
    state.segmenter = None;
    state.source = None;
}

#[cfg(test)]
fn set_embedded_dictionary_enabled(enabled: bool) {
    let mut state = SEGMENTER.write().unwrap_or_else(PoisonError::into_inner);
    state.embedded_enabled = enabled;
    state.generation = state.generation.wrapping_add(1);
    state.loaded_generation = None;
    state.segmenter = None;
    state.source = None;
}

/// Build a tiny loadable Lindera filesystem dictionary inside `dir/dict` for integration tests.
#[cfg(any(test, feature = "test-support"))]
pub fn build_test_dictionary_dir(dir: &Path, reading: &str) -> Result<(), String> {
    use std::fs;

    use lindera::dictionary::Metadata;
    use lindera::dictionary::builder::DictionaryBuilder;

    let src = dir.join("src");
    let out = dir.join("dict");
    fs::create_dir_all(&src).map_err(|e| e.to_string())?;
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;

    fs::write(
        src.join("char.def"),
        "DEFAULT 0 1 0\nKANJI 0 0 2\n0x4E00..0x9FFF KANJI\n",
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        src.join("unk.def"),
        "DEFAULT,0,0,5000,名詞,一般,*,*,*,*,*,*,*\nKANJI,0,0,5000,名詞,一般,*,*,*,*,*,*,*\n",
    )
    .map_err(|e| e.to_string())?;
    fs::write(src.join("matrix.def"), "1 1\n0 0 0\n").map_err(|e| e.to_string())?;
    fs::write(
        src.join("lex.csv"),
        format!("椎名,0,0,100,名詞,固有名詞,人名,姓,*,*,椎名,{reading},{reading}\n"),
    )
    .map_err(|e| e.to_string())?;

    let metadata = Metadata::default();
    DictionaryBuilder::new(metadata)
        .build_dictionary(&src, &out)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::sync::{Mutex, MutexGuard};

    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    pub(crate) struct StateGuard {
        _lock: MutexGuard<'static, ()>,
    }

    impl StateGuard {
        pub(crate) fn acquire() -> Self {
            let lock = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            set_external_dictionary_dir(None);
            set_bundled_dictionary_dir_override(None);
            set_embedded_dictionary_enabled(true);
            Self { _lock: lock }
        }
    }

    impl Drop for StateGuard {
        fn drop(&mut self) {
            set_external_dictionary_dir(None);
            set_bundled_dictionary_dir_override(None);
            set_embedded_dictionary_enabled(true);
        }
    }

    fn build_minimal_fs_dictionary(dir: &Path, reading: &str) {
        build_test_dictionary_dir(dir, reading).expect("build minimal lindera dictionary");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "rune-name-reading-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("mkdir temp");
        dir
    }

    #[cfg(feature = "embed-ipadic")]
    #[test]
    fn reads_a_surname_and_a_given_name() {
        let _guard = StateGuard::acquire();
        let words = words("椎名林檎");
        assert_eq!(words[0].reading.as_deref(), Some("シイナ"));
        assert!(words[0].surname);
        assert_eq!(words[1].reading.as_deref(), Some("リンゴ"));
    }

    #[cfg(feature = "embed-ipadic")]
    #[test]
    fn a_word_without_a_reading_has_none() {
        let _guard = StateGuard::acquire();
        let words = words("宇多田ヒカル");
        assert_eq!(words[0].reading.as_deref(), Some("ウタダ"));
        assert_eq!(
            (words[1].surface.as_str(), words[1].reading.as_deref()),
            ("ヒカル", None)
        );
    }

    #[cfg(feature = "embed-ipadic")]
    #[test]
    fn old_form_kanji_are_looked_up_in_their_common_form() {
        let _guard = StateGuard::acquire();
        assert_eq!(words("髙橋優")[0].reading.as_deref(), Some("タカハシ"));
        assert!(words("德永英明")[0].surname);
    }

    #[cfg(not(feature = "embed-ipadic"))]
    #[test]
    fn degrades_gracefully_without_embedded_dictionary() {
        let _guard = StateGuard::acquire();
        assert!(!dictionary_available());
        assert_eq!(active_dictionary_source(), None);
        assert!(words("椎名林檎").is_empty());
    }

    #[test]
    fn external_dictionary_hot_reloads_and_respects_tier_priority() {
        let _guard = StateGuard::acquire();
        let ext_root = temp_dir("ext");
        let bun_root = temp_dir("bun");
        build_minimal_fs_dictionary(&ext_root, "シイナガワ");
        build_minimal_fs_dictionary(&bun_root, "シイナバンドル");
        let ext_dict = ext_root.join("dict");
        let bun_dict = bun_root.join("dict");

        // Start degraded with no embedded dictionary and no filesystem dictionary.
        set_embedded_dictionary_enabled(false);
        assert_eq!(current_rules_version(), -crate::RULES_VERSION);
        assert!(!reload_dictionary());
        assert!(!dictionary_available());
        assert_eq!(active_dictionary_source(), None);
        assert!(words("椎名").is_empty());

        // Tier 2 (Bundled) activates when External is unset.
        set_bundled_dictionary_dir_override(Some(bun_dict.clone()));
        assert_eq!(current_rules_version(), crate::RULES_VERSION);
        assert!(reload_dictionary());
        assert_eq!(
            active_dictionary_source(),
            Some(DictionarySource::Bundled(bun_dict))
        );
        assert_eq!(words("椎名")[0].reading.as_deref(), Some("シイナバンドル"));

        // Tier 1 (External) overrides Tier 2 (Bundled) immediately on reload.
        set_external_dictionary_dir(Some(ext_dict.clone()));
        let ext_ver = current_rules_version();
        assert!(ext_ver >= 1000, "external rules version must be >= 1000");
        assert_ne!(ext_ver, crate::RULES_VERSION);
        assert!(reload_dictionary());
        assert_eq!(
            active_dictionary_source(),
            Some(DictionarySource::External(ext_dict))
        );
        assert_eq!(words("椎名")[0].reading.as_deref(), Some("シイナガワ"));

        // Clearing External falls back to Bundled again.
        set_external_dictionary_dir(None);
        assert!(reload_dictionary());
        assert!(matches!(
            active_dictionary_source(),
            Some(DictionarySource::Bundled(_))
        ));

        // Clearing Bundled and enabling Embedded falls back to Tier 3 when feature is enabled.
        set_bundled_dictionary_dir_override(None);
        set_embedded_dictionary_enabled(true);
        #[cfg(feature = "embed-ipadic")]
        {
            assert!(reload_dictionary());
            assert_eq!(active_dictionary_source(), Some(DictionarySource::Embedded));
        }
        #[cfg(not(feature = "embed-ipadic"))]
        {
            assert!(!reload_dictionary());
            assert_eq!(active_dictionary_source(), None);
        }

        // Verify validate_dictionary_dir succeeds on valid dict and fails on missing dir.
        assert!(validate_dictionary_dir(&ext_root.join("dict")).is_ok());
        assert!(validate_dictionary_dir(&ext_root.join("missing")).is_err());

        // Verify missing external dir does NOT latch failure across ordinary lookups.
        let late_root = temp_dir("late");
        let late_dict = late_root.join("dict");
        set_embedded_dictionary_enabled(false);
        set_external_dictionary_dir(Some(late_dict.clone()));
        assert!(!dictionary_available());
        build_minimal_fs_dictionary(&late_root, "レイトシイナ");
        assert!(dictionary_available());
        assert_eq!(
            active_dictionary_source(),
            Some(DictionarySource::External(late_dict))
        );
        assert_eq!(words("椎名")[0].reading.as_deref(), Some("レイトシイナ"));

        let _ = fs::remove_dir_all(&ext_root);
        let _ = fs::remove_dir_all(&bun_root);
        let _ = fs::remove_dir_all(&late_root);
    }
}
