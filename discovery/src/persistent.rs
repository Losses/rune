use std::fmt::Debug;
use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Serialize, de::DeserializeOwned};
use std::fs;
use std::thread;
use thiserror::Error;
use tokio::fs as tokio_fs;
use tokio::sync::{RwLock, RwLockReadGuard, broadcast};
use tokio::task;
use toml::de;
use toml::ser;

/// Represents errors that can occur during persistent data management.
///
/// This enum categorizes different types of errors encountered when working with
/// persistent data, such as file I/O issues, serialization problems, or filesystem
/// watcher errors.
#[derive(Error, Debug)]
pub enum PersistenceError {
    /// Represents file input/output errors.
    ///
    /// This error variant is used when operations like reading from or writing to a file fail.
    /// It includes the underlying `std::io::Error` and a context string to provide more
    /// information about where the error occurred.
    #[error("File I/O error while {context}: {source}")]
    Io { source: io::Error, context: String },
    /// Represents errors during TOML serialization.
    ///
    /// This error variant occurs when converting data into a TOML format string fails.
    #[error("Serialization error")]
    Serialization(#[from] ser::Error),
    /// Represents errors during TOML deserialization.
    ///
    /// This error variant occurs when parsing a TOML format string back into data fails.
    #[error("Deserialization error")]
    Deserialization(#[from] de::Error),
    /// Represents errors from the filesystem watcher.
    ///
    /// This error variant is used when the filesystem watcher encounters an issue, such as
    /// failing to set up watching or during event processing. It includes the underlying
    /// `notify::Error` and an action string to describe what the watcher was doing when the error occurred.
    #[error("Filesystem watcher error during {action}: {source}")]
    Watcher {
        source: notify::Error,
        action: String,
    },
}

/// Manages persistent data, providing file-based storage with change monitoring.
///
/// `PersistentDataManager` handles loading data from a TOML file, saving data back to the file,
/// and monitoring the file for external changes. It uses a `RwLock` to allow concurrent reads
/// and exclusive writes to the managed data, and a filesystem watcher to detect and react to
/// modifications made by other processes or users. It also provides a broadcast channel for
/// notifying subscribers of data changes.
#[derive(Debug)]
pub struct PersistentDataManager<T> {
    /// The managed data, protected by a `RwLock` for concurrent access.
    data: Arc<RwLock<T>>,
    /// The path to the file used for persistent storage of the data.
    file_path: PathBuf,
    /// Filesystem watcher for monitoring changes in the file's parent directory.
    watcher: Option<RecommendedWatcher>,
    /// Last serialized content known to this manager (either loaded or saved),
    /// used to suppress self-write notifications without unwatching.
    last_known_content: Arc<Mutex<Option<String>>>,
    /// Set during drop so the watcher thread skips queued events instead of
    /// reloading a file nobody owns anymore.
    watcher_shutdown: Arc<AtomicBool>,
    /// Joined during drop so no reload can touch the file afterwards.
    watcher_thread: Option<thread::JoinHandle<()>>,
    /// Broadcast channel sender to notify subscribers of data changes.
    change_tx: broadcast::Sender<T>,
    external_change_tx: broadcast::Sender<T>,
}

/// Takes the cross-process lock that serializes every read-modify-write of `path`.
///
/// Blocks the calling thread until the lock is free; async callers go through
/// [`lock_persistent_file_async`].
fn lock_persistent_file(path: &Path) -> Result<File, PersistenceError> {
    let lock_path = path.with_extension("lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|source| PersistenceError::Io {
            source,
            context: format!("opening lock file {}", lock_path.display()),
        })?;
    file.lock().map_err(|source| PersistenceError::Io {
        source,
        context: format!("locking persistent file {}", path.display()),
    })?;
    Ok(file)
}

async fn lock_persistent_file_async(path: &Path) -> Result<File, PersistenceError> {
    let path = path.to_path_buf();
    task::spawn_blocking(move || lock_persistent_file(&path))
        .await
        .map_err(|error| PersistenceError::Io {
            source: io::Error::other(error),
            context: "waiting for the persistent file lock".to_string(),
        })?
}

impl<T> Drop for PersistentDataManager<T> {
    fn drop(&mut self) {
        // Taking the watcher closes the event channel; joining the thread
        // guarantees no reload touches the file after the manager is gone.
        self.watcher_shutdown.store(true, Ordering::Relaxed);
        drop(self.watcher.take());
        if let Some(watcher_thread) = self.watcher_thread.take() {
            let _ = watcher_thread.join();
        }
    }
}

impl<T> PersistentDataManager<T>
where
    T: Serialize + DeserializeOwned + Default + Send + Sync + Clone + Debug + 'static,
{
    /// Creates a new `PersistentDataManager` instance, initializing data from a file or default value.
    ///
    /// This constructor attempts to load data from the specified file path. If the file exists,
    /// it deserializes the TOML content into the managed data `T`. If the file does not exist,
    /// it creates a new file and initializes it with the default value of `T`. It also sets up
    /// a filesystem watcher to monitor the file for external changes and a broadcast channel
    /// for change notifications.
    ///
    /// # Arguments
    /// * `path` - The file path for persistent storage. The parent directory will be created if it does not exist.
    ///
    /// # Returns
    /// `Result<Self, PersistenceError>` - A `Result` containing the new `PersistentDataManager` instance,
    ///                                     or a `PersistenceError` if initialization fails.
    ///
    /// # Errors
    /// Returns `PersistenceError` if:
    /// - Parent directory creation fails.
    /// - File reading or writing fails.
    /// - TOML serialization or deserialization fails.
    /// - Filesystem watcher initialization or file watching setup fails.
    pub fn new<P: AsRef<Path>>(path: P) -> Result<Self, PersistenceError> {
        let path = path.as_ref();
        let file_path = path.to_path_buf();

        // Ensure parent directory exists
        if let Some(parent) = file_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| PersistenceError::Io {
                source: e,
                context: format!("creating parent directory {}", parent.display()),
            })?;
        }

        // Initialize data from file or create new
        let (initial_data, initial_content) = if file_path.exists() {
            let content = fs::read_to_string(&file_path).map_err(|e| PersistenceError::Io {
                source: e,
                context: format!("reading file {}", file_path.display()),
            })?;
            (toml::from_str(&content)?, content)
        } else {
            let default_data = T::default();
            let content = toml::to_string(&default_data)?;
            fs::write(&file_path, &content).map_err(|e| PersistenceError::Io {
                source: e,
                context: format!("writing to file {}", file_path.display()),
            })?;
            (default_data, content)
        };

        // Watch the parent directory (non-recursively) rather than the file
        // itself so atomic temp-file + rename replacements from other processes
        // remain observable on inotify and other OS backends.
        let watch_dir = file_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let (fs_tx, fs_rx) = mpsc::channel();
        let mut watcher =
            notify::recommended_watcher(fs_tx).map_err(|e| PersistenceError::Watcher {
                source: e,
                action: "creating watcher".to_string(),
            })?;
        watcher
            .watch(watch_dir, RecursiveMode::NonRecursive)
            .map_err(|e| PersistenceError::Watcher {
                source: e,
                action: format!("watching directory {}", watch_dir.display()),
            })?;

        // Create broadcast channel for change notifications
        let (change_tx, _) = broadcast::channel::<T>(128);
        let (external_change_tx, _) = broadcast::channel::<T>(128);

        let mut manager = Self {
            data: Arc::new(RwLock::new(initial_data)),
            file_path,
            watcher: Some(watcher),
            last_known_content: Arc::new(Mutex::new(Some(initial_content))),
            watcher_shutdown: Arc::new(AtomicBool::new(false)),
            watcher_thread: None,
            change_tx,
            external_change_tx,
        };

        // Start the file monitoring thread
        manager.watcher_thread = Some(manager.start_file_watcher(fs_rx));
        Ok(manager)
    }

    /// Starts a background thread to monitor the persistent file for changes.
    ///
    /// This private method spawns a new thread that listens for filesystem events from the `notify` watcher.
    /// When a modify event is detected for the watched file, it reads the file content, deserializes it,
    /// and updates the in-memory data. It also sends a notification through the broadcast channel to inform
    /// subscribers about the data change. A debouncing mechanism is implemented with a short sleep to avoid
    /// reacting to intermediate file states during rapid writes.
    ///
    /// # Arguments
    /// * `rx` - The `mpsc::Receiver` for filesystem events from the `notify` watcher.
    fn start_file_watcher(
        &self,
        rx: mpsc::Receiver<notify::Result<notify::Event>>,
    ) -> thread::JoinHandle<()> {
        let data_clone = self.data.clone();
        let path_clone = self.file_path.clone();
        let target_file_name = self
            .file_path
            .file_name()
            .map(std::ffi::OsStr::to_os_string);
        let last_known_content = self.last_known_content.clone();
        let tx_clone = self.change_tx.clone();
        let external_tx_clone = self.external_change_tx.clone();
        let shutdown = self.watcher_shutdown.clone();

        thread::spawn(move || {
            for event in rx {
                if shutdown.load(Ordering::Relaxed) {
                    break;
                }
                match event {
                    Ok(event)
                        if matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) =>
                    {
                        let matches_target = event.paths.iter().any(|p| match &target_file_name {
                            Some(name) => p.file_name() == Some(name.as_os_str()),
                            None => p == &path_clone,
                        });
                        if matches_target {
                            thread::sleep(Duration::from_millis(100)); // Debounce to avoid reacting to partial saves
                            if shutdown.load(Ordering::Relaxed) {
                                break;
                            }
                            // A removed file needs no reload; taking the file
                            // lock would recreate it inside a directory that
                            // may be under removal.
                            if !path_clone.exists() {
                                continue;
                            }
                            // Same order as `update`: data lock, then file lock. The
                            // opposite order deadlocks against a concurrent update.
                            let mut data = data_clone.blocking_write();
                            let _lock = match lock_persistent_file(&path_clone) {
                                Ok(lock) => lock,
                                Err(e) => {
                                    eprintln!("Error locking file during watch: {e}");
                                    continue;
                                }
                            };
                            match fs::read_to_string(&path_clone) {
                                Ok(content) => {
                                    {
                                        let mut known = last_known_content
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner());
                                        if known.as_deref() == Some(content.as_str()) {
                                            continue;
                                        }
                                        *known = Some(content.clone());
                                    }
                                    if let Ok(new_data) = toml::from_str::<T>(&content) {
                                        *data = new_data.clone();
                                        let _ = tx_clone.send(new_data.clone());
                                        let _ = external_tx_clone.send(new_data);
                                    }
                                }
                                Err(e) => eprintln!(
                                    "Error reading file during watch: {}",
                                    PersistenceError::Io {
                                        source: e,
                                        context: format!(
                                            "reading file during watch {}",
                                            path_clone.display()
                                        )
                                    }
                                ),
                            }
                        }
                    }
                    Err(e) => eprintln!(
                        "Watcher error: {}",
                        PersistenceError::Watcher {
                            source: e,
                            action: "monitoring file changes".to_string()
                        }
                    ),
                    _ => {} // Ignore other event types
                }
            }
        })
    }

    /// Saves the current in-memory data to the persistent storage file.
    ///
    /// This method serializes the current data into TOML format and writes it to the file specified
    /// during initialization. It temporarily stops file watching during the save operation to prevent
    /// recursive update triggers if the save operation itself causes a file modification event.
    ///
    /// # Returns
    /// `Result<(), PersistenceError>` - A `Result` indicating success or failure due to a `PersistenceError`.
    ///
    /// # Errors
    /// Returns `PersistenceError` if:
    /// - TOML serialization fails.
    /// - File writing fails.
    /// - Filesystem watcher unwatching or re-watching fails.
    pub async fn save(&self) -> Result<(), PersistenceError> {
        let data = self.data.read().await; // Acquire read lock to get current data
        let _file_lock = lock_persistent_file_async(&self.file_path).await?;
        self.save_internal(&*data).await // Call internal save with dereferenced data
    }

    /// Internal save function that handles atomic serialization and persistence.
    ///
    /// Records the saved content in `last_known_content` while the data and file
    /// locks are held so the parent-directory watcher ignores our own writes
    /// without ever unwatching.
    async fn save_internal(&self, data: &T) -> Result<(), PersistenceError> {
        let content = toml::to_string(data)?;

        // Respect read-only target permissions before atomic rename (which on Unix
        // only checks parent directory permissions).
        if let Ok(meta) = tokio_fs::metadata(&self.file_path).await
            && meta.permissions().readonly()
        {
            return Err(PersistenceError::Io {
                source: std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "target file is read-only",
                ),
                context: format!("writing to file {}", self.file_path.display()),
            });
        }

        // Write serialized content atomically via a sibling temporary file + rename
        let parent = self
            .file_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = self
            .file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("persistent");
        let tmp_path = parent.join(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));

        match tokio_fs::write(&tmp_path, &content).await {
            Ok(()) => match tokio_fs::rename(&tmp_path, &self.file_path).await {
                Ok(()) => {
                    let mut known = self
                        .last_known_content
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    *known = Some(content);
                    Ok(())
                }
                Err(e) => {
                    let _ = tokio_fs::remove_file(&tmp_path).await;
                    Err(PersistenceError::Io {
                        source: e,
                        context: format!(
                            "renaming temporary file {} to {}",
                            tmp_path.display(),
                            self.file_path.display()
                        ),
                    })
                }
            },
            Err(e) => {
                let _ = tokio_fs::remove_file(&tmp_path).await;
                Err(PersistenceError::Io {
                    source: e,
                    context: format!("writing temporary file {}", tmp_path.display()),
                })
            }
        }
    }

    /// Obtains a read lock on the managed data, allowing concurrent read access.
    ///
    /// This method asynchronously acquires a read lock on the internally managed data and returns
    /// a `RwLockReadGuard`. This guard allows read-only access to the data and will release the lock
    /// when it goes out of scope. Multiple read locks can be held simultaneously.
    ///
    /// # Returns
    /// `RwLockReadGuard<'_, T>` - A read guard for accessing the managed data.
    pub async fn read(&self) -> RwLockReadGuard<'_, T> {
        self.data.read().await
    }

    // People may need this later?
    // /// Obtains a write lock on the managed data.
    // pub async fn write(&self) -> RwLockWriteGuard<'_, T> {
    //     self.data.write().await
    // }

    /// Updates the managed data using a provided function and automatically saves the changes.
    ///
    /// This method takes a closure `updater` that operates on a clone of the current data. The closure
    /// should modify the data and return both the modified data and a result value. After the updater
    /// function completes successfully, this method saves the modified data to the persistent file and
    /// only then replaces the managed data and notifies subscribers. If the save fails, the managed
    /// data and subscribers are left untouched.
    ///
    /// # Arguments
    /// * `updater` - A closure that takes a clone of the current data, modifies it, and returns
    ///   a `Result` containing a tuple of the updated data and a result value of type `R`.
    ///
    /// # Returns
    /// * `Result<R, E>` - The result of the update operation as returned by the `updater` closure.
    ///   The error type `E` must be able to be created from `PersistenceError`.
    ///
    /// # Type Parameters
    /// * `F` - The type of the updater closure.
    /// * `Fut` - The type of the future returned by the updater closure.
    /// * `R` - The type of the result value returned by the updater closure.
    /// * `E` - The error type that can be returned by the updater closure and must be able to handle `PersistenceError`.
    pub async fn update<F, Fut, R, E>(&self, updater: F) -> Result<R, E>
    where
        F: FnOnce(T) -> Fut,
        Fut: Future<Output = Result<(T, R), E>>,
        E: From<PersistenceError>,
    {
        self.update_with_commit(updater, || Ok(())).await
    }

    /// Like [`update`](Self::update), but runs `commit` once the updated data is saved and before
    /// it is published.
    ///
    /// `commit` runs while the data and file locks are still held, so it can apply side effects
    /// that must only happen once the new data is durable. If `commit` fails, the previous data is
    /// written back (best effort; a failed write-back is logged), the managed data and
    /// subscribers are left untouched, and the commit error is returned.
    ///
    /// # Errors
    /// Returns the updater's error, a `PersistenceError` from reading or saving the file, or the
    /// error returned by `commit`.
    pub async fn update_with_commit<F, Fut, R, E, C>(&self, updater: F, commit: C) -> Result<R, E>
    where
        F: FnOnce(T) -> Fut,
        Fut: Future<Output = Result<(T, R), E>>,
        C: FnOnce() -> Result<(), E>,
        E: From<PersistenceError>,
    {
        // In-process writers queue on the data lock first, so only one task per
        // manager ever waits on the file lock. Another process holding the file
        // lock blocks a blocking-pool thread, never a runtime worker.
        let mut data = self.data.write().await;
        let _file_lock = lock_persistent_file_async(&self.file_path)
            .await
            .map_err(E::from)?;
        // Another manager on the same file may have written since our last load.
        let current_data = match tokio_fs::read_to_string(&self.file_path).await {
            Ok(content) => toml::from_str(&content)
                .map_err(|error| E::from(PersistenceError::Deserialization(error)))?,
            Err(source) if source.kind() == ErrorKind::NotFound => (*data).clone(),
            Err(source) => {
                return Err(E::from(PersistenceError::Io {
                    source,
                    context: format!("reading file {} before update", self.file_path.display()),
                }));
            }
        };
        let (new_data, result) = updater(current_data.clone()).await?;
        self.save_internal(&new_data).await.map_err(E::from)?;
        if let Err(error) = commit() {
            if let Err(restore_error) = self.save_internal(&current_data).await {
                log::warn!(
                    "Could not restore {} after a failed update: {restore_error}",
                    self.file_path.display()
                );
            }
            return Err(error);
        }
        *data = new_data.clone();
        let _ = self.change_tx.send(new_data);
        Ok(result)
    }

    /// Returns a broadcast receiver for change notifications.
    ///
    /// This method provides a `broadcast::Receiver` that can be used to subscribe to notifications
    /// whenever the managed data is changed. Changes can originate from direct updates through the
    /// `update` method or from external modifications detected by the filesystem watcher.
    ///
    /// # Returns
    /// `broadcast::Receiver<T>` - A receiver for data change notifications. Each subscriber will
    ///                             receive a clone of the data whenever it is updated.
    pub fn subscribe(&self) -> broadcast::Receiver<T> {
        self.change_tx.subscribe()
    }

    /// Returns a receiver for changes loaded from the watched file.
    pub fn subscribe_external(&self) -> broadcast::Receiver<T> {
        self.external_change_tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct TestConfig {
        value: u64,
    }

    #[tokio::test]
    async fn atomic_save_persists_data_without_leaving_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("config.toml");
        let manager: PersistentDataManager<TestConfig> =
            PersistentDataManager::new(&file_path).unwrap();

        manager
            .update(|mut cfg| async move {
                cfg.value = 42;
                Ok::<_, anyhow::Error>((cfg, ()))
            })
            .await
            .unwrap();

        assert_eq!(manager.read().await.value, 42);
        let content = tokio_fs::read_to_string(&file_path).await.unwrap();
        assert!(content.contains("value = 42"));

        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(entries.contains(&"config.toml".to_owned()));
        assert!(!entries.iter().any(|name| name.ends_with(".tmp")));
    }

    #[tokio::test]
    async fn atomic_rename_from_another_manager_triggers_reload_and_notification() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("config.toml");
        let watcher_mgr: PersistentDataManager<TestConfig> =
            PersistentDataManager::new(&file_path).unwrap();
        let writer_mgr: PersistentDataManager<TestConfig> =
            PersistentDataManager::new(&file_path).unwrap();

        let mut rx = watcher_mgr.subscribe();
        let mut ext_rx = watcher_mgr.subscribe_external();

        writer_mgr
            .update(|mut cfg| async move {
                cfg.value = 99;
                Ok::<_, anyhow::Error>((cfg, ()))
            })
            .await
            .unwrap();

        let received = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("timed out waiting for reload notification")
            .expect("broadcast channel closed");
        assert_eq!(received.value, 99);

        let received_ext = tokio::time::timeout(Duration::from_secs(5), ext_rx.recv())
            .await
            .expect("timed out waiting for external change notification")
            .expect("external broadcast channel closed");
        assert_eq!(received_ext.value, 99);
        assert_eq!(watcher_mgr.read().await.value, 99);

        // Verify a second atomic replacement still triggers after the inode changed.
        writer_mgr
            .update(|mut cfg| async move {
                cfg.value = 123;
                Ok::<_, anyhow::Error>((cfg, ()))
            })
            .await
            .unwrap();

        let received_second = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("timed out waiting for second reload notification")
            .expect("broadcast channel closed");
        assert_eq!(received_second.value, 123);
        assert_eq!(watcher_mgr.read().await.value, 123);
    }
}
