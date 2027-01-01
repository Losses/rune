use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use directories::ProjectDirs;
use once_cell::sync::OnceCell;

static CONFIG_DIR: OnceCell<PathBuf> = OnceCell::new();
static CACHE_DIR: OnceCell<PathBuf> = OnceCell::new();

fn ensure_dir(path: &Path, label: &str) -> Result<PathBuf> {
    let owned = path.to_path_buf();
    if owned.exists() {
        if owned.is_file() {
            return Err(anyhow!("{label} directory path is a file: {owned:?}"));
        }
    } else {
        fs::create_dir_all(&owned)?;
    }
    Ok(owned)
}

pub fn get_config_dir() -> Result<&'static PathBuf> {
    CONFIG_DIR.get_or_try_init(|| {
        let proj_dirs = ProjectDirs::from("ci", "not", "rune")
            .ok_or_else(|| anyhow!("Failed to get project directories"))?;
        ensure_dir(proj_dirs.config_dir(), "Config")
    })
}

// Alternative: If you prefer to return owned PathBuf and handle the error differently
pub fn get_config_dir_owned() -> Result<PathBuf> {
    get_config_dir().cloned()
}

/// Returns the platform-appropriate cache directory for Rune, creating it if needed.
pub fn get_cache_dir() -> Result<&'static PathBuf> {
    CACHE_DIR.get_or_try_init(|| {
        let proj_dirs = ProjectDirs::from("ci", "not", "rune")
            .ok_or_else(|| anyhow!("Failed to get project directories"))?;
        ensure_dir(proj_dirs.cache_dir(), "Cache")
    })
}

/// Returns an owned copy of Rune's platform-appropriate cache directory.
pub fn get_cache_dir_owned() -> Result<PathBuf> {
    get_cache_dir().cloned()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use directories::ProjectDirs;

    use super::ensure_dir;

    #[test]
    fn ensure_dir_creates_directory_and_rejects_file_collision() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b").join("cache");
        assert_eq!(ensure_dir(&nested, "Cache").unwrap(), nested);
        assert!(nested.is_dir());
        // Calling again on an existing directory succeeds idempotently.
        assert_eq!(ensure_dir(&nested, "Cache").unwrap(), nested);

        let collision = dir.path().join("occupied");
        fs::write(&collision, b"file").unwrap();
        let error = ensure_dir(&collision, "Cache").unwrap_err();
        assert!(error.to_string().contains("Cache directory path is a file"));
    }

    #[test]
    fn project_dirs_reports_distinct_config_and_cache_paths_without_writing_host() {
        let proj_dirs = ProjectDirs::from("ci", "not", "rune").unwrap();
        assert!(!proj_dirs.config_dir().as_os_str().is_empty());
        assert!(!proj_dirs.cache_dir().as_os_str().is_empty());
        #[cfg(not(target_os = "windows"))]
        assert_ne!(proj_dirs.config_dir(), proj_dirs.cache_dir());
    }
}
