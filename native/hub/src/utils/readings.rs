//! Keep the letters of artists and albums up to date with their library, in the background.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use database::actions::readings::{readings_outdated, refresh_readings};
use log::warn;
use tokio::sync::Mutex;

use crate::{library_pool::LibraryHandle, messages::LibraryContentChanged};

use super::Broadcaster;

/// The refreshes of one open library, so that only one runs at a time.
#[derive(Default)]
pub(crate) struct ReadingRefresh {
    /// Held by the task that is refreshing.
    running: Mutex<()>,
    /// Whether a request has come in that no refresh has started for.
    queued: AtomicBool,
}

/// Why a library may need new letters.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshReason {
    /// It was opened. Its letters are right unless this version of Rune reads names in a new way.
    Opened,
    /// A scan or a sync changed its names or tags.
    ContentChanged,
}

/// Work out the letters of `library` again and have the pages reload if any changed.
///
/// Returns at once. The library stays open until the refresh ends, and a failure leaves the
/// letters as they were.
pub(crate) fn request_reading_refresh(
    library: LibraryHandle,
    broadcaster: Arc<dyn Broadcaster>,
    reason: RefreshReason,
) {
    tokio::spawn(async move {
        if reason == RefreshReason::Opened {
            match readings_outdated(&library.main_db).await {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    warn!("Could not check how names are read: {error:#}");
                    return;
                }
            }
        }
        let refresh = library.readings.clone();
        // The request that is already queued has yet to start, so it covers this one too.
        if refresh.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let _running = refresh.running.lock().await;
        while refresh.queued.swap(false, Ordering::AcqRel) {
            match refresh_readings(&library.main_db).await {
                Ok(0) => {}
                Ok(_) => broadcaster.broadcast(&LibraryContentChanged {
                    path: library.display_name.clone(),
                }),
                Err(error) => warn!("Could not work out how names are read: {error:#}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use anyhow::{Context, Result};
    use database::{
        actions::utils::generate_group_name,
        connection::check_storage_mode,
        entities::{collection_readings, portable_artists},
        library_registry::{LibraryRegistry, resolve_library},
    };
    use fsio::FsIo;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Set};
    use tempfile::TempDir;
    use tokio::{sync::mpsc, time::timeout};
    use uuid::Uuid;

    use crate::{
        library_pool::LibraryPool,
        test_wait::{wait_deadline, wait_until},
        utils::RinfRustSignal,
    };

    use super::*;

    struct Recorded(mpsc::UnboundedSender<String>);

    impl Broadcaster for Recorded {
        fn broadcast(&self, message: &dyn RinfRustSignal) {
            let _ = self.0.send(message.name().to_owned());
        }
    }

    struct Fixture {
        _dir: TempDir,
        pool: Arc<LibraryPool>,
        library_id: Uuid,
        broadcaster: Arc<dyn Broadcaster>,
        sent: mpsc::UnboundedReceiver<String>,
    }

    impl Fixture {
        /// A closed, empty library that nothing refreshes on its own.
        async fn new() -> Result<Self> {
            let dir = TempDir::new()?;
            let root = dir.path().join("media").to_string_lossy().into_owned();
            let fsio = FsIo::new();
            let mode = check_storage_mode(&fsio, &root)?;
            let mut registry = LibraryRegistry::load(dir.path())?;
            let library_id = resolve_library(&fsio, &mut registry, &root, "Test", mode)
                .await?
                .catalog_library_id()
                .context("the library has no id")?;
            let pool = LibraryPool::with_idle_timeout(
                dir.path(),
                dir.path(),
                &Uuid::new_v4().to_string(),
                Duration::from_millis(50),
            )?;
            let (sender, sent) = mpsc::unbounded_channel();
            Ok(Self {
                _dir: dir,
                pool,
                library_id,
                broadcaster: Arc::new(Recorded(sender)),
                sent,
            })
        }

        /// Refresh the library whenever it opens from now on, as the app does.
        fn refresh_when_opened(&self) {
            let broadcaster = self.broadcaster.clone();
            self.pool.set_opened_hook(Arc::new(move |library| {
                request_reading_refresh(library, broadcaster.clone(), RefreshReason::Opened);
            }));
        }

        fn request(&self, library: &LibraryHandle) {
            request_reading_refresh(
                library.clone(),
                self.broadcaster.clone(),
                RefreshReason::ContentChanged,
            );
        }

        async fn next_message(&mut self) -> Result<String> {
            timeout(wait_deadline(), self.sent.recv())
                .await
                .context("timed out waiting for the pages to be told")?
                .context("nothing can be sent any more")
        }

        /// Whether nothing was sent, and nothing is within a moment from now.
        async fn is_quiet(&mut self) -> bool {
            timeout(Duration::from_millis(300), self.sent.recv())
                .await
                .is_err()
        }

        async fn wait_closed(&self) -> Result<()> {
            wait_until("the idle library to close", || async {
                Ok(self
                    .pool
                    .acquire_open_background(self.library_id)
                    .await
                    .is_none()
                    .then_some(()))
            })
            .await
        }
    }

    async fn add_artist(library: &LibraryHandle, name: &str) -> Result<()> {
        portable_artists::Entity::insert(portable_artists::ActiveModel {
            source_uuid: Set(Uuid::new_v4().to_string()),
            name: Set(name.to_owned()),
            group: Set(generate_group_name(name)),
            ..Default::default()
        })
        .exec_without_returning(&*library.main_db)
        .await?;
        Ok(())
    }

    async fn letters(library: &LibraryHandle) -> Result<Vec<String>> {
        Ok(collection_readings::Entity::find()
            .filter(collection_readings::Column::Kind.eq("artist"))
            .all(&*library.main_db)
            .await?
            .into_iter()
            .map(|row| row.group)
            .collect())
    }

    #[tokio::test]
    async fn an_opened_library_gets_its_letters() -> Result<()> {
        let mut f = Fixture::new().await?;
        let library = f.pool.acquire(f.library_id).await?;
        add_artist(&library, "宇多田ヒカル").await?;
        drop(library);
        f.wait_closed().await?;

        f.refresh_when_opened();
        let library = f.pool.acquire(f.library_id).await?;
        assert_eq!(f.next_message().await?, "LibraryContentChanged");
        assert_eq!(letters(&library).await?, ["U"]);
        assert!(f.is_quiet().await);
        Ok(())
    }

    #[tokio::test]
    async fn an_up_to_date_library_is_left_alone() -> Result<()> {
        let mut f = Fixture::new().await?;
        let library = f.pool.acquire(f.library_id).await?;
        add_artist(&library, "宇多田ヒカル").await?;
        refresh_readings(&library.main_db).await?;
        drop(library);
        f.wait_closed().await?;

        f.refresh_when_opened();
        let library = f.pool.acquire(f.library_id).await?;
        assert!(f.is_quiet().await);
        assert_eq!(letters(&library).await?, ["U"]);
        Ok(())
    }

    #[tokio::test]
    async fn a_change_during_a_refresh_is_not_lost() -> Result<()> {
        let mut f = Fixture::new().await?;
        let library = f.pool.acquire(f.library_id).await?;
        let refresh = library.readings.clone();
        let running = refresh.running.lock().await;
        f.request(&library);
        add_artist(&library, "宇多田ヒカル").await?;
        f.request(&library);
        drop(running);

        assert_eq!(f.next_message().await?, "LibraryContentChanged");
        assert_eq!(letters(&library).await?, ["U"]);
        assert!(f.is_quiet().await);
        Ok(())
    }

    #[tokio::test]
    async fn an_idle_library_still_closes() -> Result<()> {
        let mut f = Fixture::new().await?;
        let library = f.pool.acquire(f.library_id).await?;
        add_artist(&library, "宇多田ヒカル").await?;
        f.request(&library);
        drop(library);
        assert_eq!(f.next_message().await?, "LibraryContentChanged");
        f.wait_closed().await
    }
}
