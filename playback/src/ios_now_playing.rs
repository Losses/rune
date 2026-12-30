//! iOS: the Now Playing info on the lock screen and in Control Center, and the remote commands
//! that come from there, in place of souvlaki's `MediaControls`. Souvlaki's other types are used
//! as they are, so the hub drives this the way it drives souvlaki elsewhere.
//!
//! The state that is shown, the metadata, the elapsed time, the rate and the artwork, is Rust's
//! and sits behind a lock. Every write builds the whole dictionary from it and sets it on
//! `MPNowPlayingInfoCenter`, so no write reads the center's dictionary back and none undoes
//! another. The rate is always given: without it the center assumes 1.0 and moves a paused
//! track's progress on.
//!
//! The hub reports playback about ten times a second. The center moves the elapsed time on by
//! itself at the rate it was given, so a report is only written when the rate changes, when the
//! position jumps away from where the center has moved it, as after a seek, or when new metadata
//! came. [`ShownPlayback`] decides that in plain Rust, built on every platform for its tests.
//! Android's media session moves its position on the same way, and decides its writes with it
//! too.
//!
//! Threads. Every MediaPlayer call happens on the main thread: registering and removing the
//! command targets, enabling and disabling the commands, making the artwork object and setting
//! the dictionary. Made from the hub's thread, which runs no run loop, they did not reliably reach
//! the system, and Control Center showed the commands disabled. The hub calls `MediaControls` from
//! that thread, and artwork loads on a thread of its own, so `MediaControls` keeps the state and
//! decides the writes on the caller's thread, under the lock, and queues each MediaPlayer call on
//! the main queue with a copy of what it needs.
//!
//! The main queue runs its work one at a time, in the order it was queued. Writes are queued while
//! the lock is held, so they are queued in the order they were decided, and the elapsed time each
//! carries is the one decided then. A call is never made right away, even on the main thread, so
//! none overtakes one queued before it, and of an attach and a detach the one made last holds.
//! What only the main thread touches, the targets and the artwork object, sits in a
//! `MainThreadOnly`.
//!
//! Images load off the main thread, as `UIImage` is sendable (`NS_SWIFT_SENDABLE` in UIKit's
//! header). A command handler only calls the hub's handler, which is `Send` but not `Sync`, under a
//! lock of its own, so it does not matter which thread the command center calls it on.

#[cfg(target_os = "ios")]
pub(crate) use ios::MediaControls;

#[cfg(target_os = "ios")]
mod ios {
    use std::cell::RefCell;
    use std::fs;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::ptr;
    use std::ptr::NonNull;
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::dummy_souvlaki::{
        Error, MediaControlEvent, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    };
    use block2::RcBlock;
    use dispatch2::DispatchQueue;
    use log::{debug, error, warn};
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, MainThreadMarker, msg_send};
    use objc2_core_foundation::CGSize;
    use objc2_foundation::{NSData, NSMutableDictionary, NSNumber, NSString};
    use objc2_media_player::{
        MPChangePlaybackPositionCommandEvent, MPMediaItemArtwork, MPMediaItemPropertyAlbumTitle,
        MPMediaItemPropertyArtist, MPMediaItemPropertyArtwork, MPMediaItemPropertyPlaybackDuration,
        MPMediaItemPropertyTitle, MPNowPlayingInfoCenter,
        MPNowPlayingInfoPropertyElapsedPlaybackTime, MPNowPlayingInfoPropertyPlaybackRate,
        MPRemoteCommand, MPRemoteCommandCenter, MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
    };
    use objc2_ui_kit::UIImage;

    use crate::shown_playback::ShownPlayback;

    /// What the lock screen shows. Every write hands the main thread a copy of it.
    struct State {
        title: Option<String>,
        artist: Option<String>,
        album: Option<String>,
        duration: Option<Duration>,
        image: Option<Retained<UIImage>>,
        // Counts the metadata, so that artwork that loads after newer metadata came is dropped.
        generation: u64,
        playback: ShownPlayback,
        // A platform host holds Now Playing for the track it plays, so nothing is written.
        yielded: bool,
    }

    /// The contents of the center's dictionary at one moment, for a write on the main thread.
    struct Info {
        title: Option<String>,
        artist: Option<String>,
        album: Option<String>,
        duration: Option<Duration>,
        image: Option<Retained<UIImage>>,
        rate: f64,
        elapsed: Duration,
    }

    impl State {
        /// What the center shows from `now` on.
        fn info(&mut self, now: Instant) -> Info {
            let (rate, elapsed) = self.playback.write_at(now);
            Info {
                title: self.title.clone(),
                artist: self.artist.clone(),
                album: self.album.clone(),
                duration: self.duration,
                image: self.image.clone(),
                rate,
                elapsed,
            }
        }
    }

    /// What only the main thread touches: the targets that `attach` added, each with its command,
    /// and the artwork object for the image shown, so that every write hands the center the same
    /// one.
    #[derive(Default)]
    struct MainState {
        targets: Vec<(Retained<MPRemoteCommand>, Retained<AnyObject>)>,
        artwork: Option<(Retained<UIImage>, Retained<MPMediaItemArtwork>)>,
    }

    /// A value only used on the main thread, which may be moved anywhere: it is dropped on the
    /// main thread as well.
    struct MainThreadOnly<T: 'static>(Option<T>);

    // SAFETY: the value is only reached with a `MainThreadMarker`, and dropped on the main thread.
    unsafe impl<T: 'static> Send for MainThreadOnly<T> {}
    // SAFETY: as above.
    unsafe impl<T: 'static> Sync for MainThreadOnly<T> {}

    impl<T: 'static> MainThreadOnly<T> {
        fn new(value: T) -> Self {
            Self(Some(value))
        }

        fn get(&self, _mtm: MainThreadMarker) -> &T {
            self.0.as_ref().expect("present until dropped")
        }
    }

    impl<T: 'static> Drop for MainThreadOnly<T> {
        fn drop(&mut self) {
            let Some(value) = self.0.take() else { return };
            if MainThreadMarker::new().is_some() {
                drop(value);
                return;
            }
            struct AssertSend<T>(T);
            // SAFETY: the value only moves to the main thread, where it is dropped.
            unsafe impl<T> Send for AssertSend<T> {}
            let value = AssertSend(value);
            // Not `exec_sync`: the main thread may be waiting for this one.
            DispatchQueue::main().exec_async(move || {
                let value = value;
                drop(value.0);
            });
        }
    }

    /// What the main thread keeps for the lock screen.
    type OnMain = MainThreadOnly<RefCell<MainState>>;

    /// Runs `f` on the main thread, from the main queue. Never calls `f` right away, even on
    /// the main thread: a call made there and then would overtake the ones queued before it, and
    /// the writes, and the attaches and detaches, must reach the system in the order they were
    /// made.
    fn on_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
        DispatchQueue::main().exec_async(move || {
            // SAFETY: the main queue runs its work on the main thread.
            let mtm = unsafe { MainThreadMarker::new_unchecked() };
            // A panic must not unwind into the dispatch queue.
            if catch_unwind(AssertUnwindSafe(|| f(mtm))).is_err() {
                error!("A Now Playing call on the main thread panicked");
            }
        });
    }

    /// What the remote commands are sent to.
    type Handler = Arc<Mutex<dyn Fn(MediaControlEvent) + Send>>;

    /// A handle to the lock screen's Now Playing info and remote commands, with the API of
    /// souvlaki's `MediaControls`.
    pub struct MediaControls {
        state: Arc<Mutex<State>>,
        main: Arc<OnMain>,
        // The handler that `attach` was given, for the targets to come back with once a host
        // that held Now Playing lets go.
        handler: Option<Handler>,
    }

    impl MediaControls {
        pub fn new(_config: PlatformConfig<'_>) -> Result<Self, Error> {
            let state = State {
                title: None,
                artist: None,
                album: None,
                duration: None,
                image: None,
                generation: 0,
                playback: ShownPlayback::new(Instant::now()),
                yielded: false,
            };
            Ok(Self {
                state: Arc::new(Mutex::new(state)),
                main: Arc::new(MainThreadOnly::new(RefCell::new(MainState::default()))),
                handler: None,
            })
        }

        /// Sends the events of the remote commands that souvlaki enables to `event_handler`. The
        /// other commands are left as they are.
        pub fn attach<F>(&mut self, event_handler: F) -> Result<(), Error>
        where
            F: Fn(MediaControlEvent) + Send + 'static,
        {
            self.detach()?;
            let handler: Handler = Arc::new(Mutex::new(event_handler));
            self.handler = Some(Arc::clone(&handler));
            let main = Arc::clone(&self.main);
            on_main(move |mtm| main.get(mtm).borrow_mut().attach(&handler));
            Ok(())
        }

        /// A platform host plays the current track and shows Now Playing for it itself, in the
        /// app's own place. Rune's command targets go, so that a command from the lock screen
        /// reaches the host alone rather than acting twice, and so does what Rune showed, so that
        /// the lock screen never shows Rune's earlier track over the host's, nor again once the
        /// host lets go: the next metadata Rune sets is shown then, and a report without any, as
        /// of a stop, shows no track. The commands stay enabled, as the host may use the same
        /// ones. Nothing is shown until `reclaim_commands`. Yielding again does it all again,
        /// which costs nothing when it is done already and finishes it when the main thread did
        /// not get through it the first time.
        pub fn yield_commands(&mut self) -> Result<(), Error> {
            {
                let mut state = lock(&self.state);
                state.yielded = true;
                state.title = None;
                state.artist = None;
                state.album = None;
                state.duration = None;
                state.image = None;
                // Artwork still loading for what was shown is dropped when it lands.
                state.generation = state.generation.wrapping_add(1);
            }
            let main = Arc::clone(&self.main);
            on_main(move |mtm| main.get(mtm).borrow_mut().yield_commands());
            Ok(())
        }

        /// The host let go of Now Playing. Rune's command targets come back, and the next report
        /// is shown whatever it says.
        pub fn reclaim_commands(&mut self) -> Result<(), Error> {
            {
                let mut state = lock(&self.state);
                if !state.yielded {
                    return Ok(());
                }
                state.yielded = false;
                state.playback.mark_stale();
            }
            if let Some(handler) = &self.handler {
                let handler = Arc::clone(handler);
                let main = Arc::clone(&self.main);
                on_main(move |mtm| main.get(mtm).borrow_mut().attach(&handler));
            }
            Ok(())
        }

        /// Removes the targets that `attach` added and disables their commands. The handler goes
        /// too, so that a host letting go of Now Playing later brings no targets back.
        pub fn detach(&mut self) -> Result<(), Error> {
            self.handler = None;
            let main = Arc::clone(&self.main);
            on_main(move |mtm| main.get(mtm).borrow_mut().detach());
            Ok(())
        }

        /// Shows the player's playback, if it is not what the lock screen shows already.
        pub fn set_playback(
            &mut self,
            playback: MediaPlayback,
            buffering: bool,
        ) -> Result<(), Error> {
            let now = Instant::now();
            let mut state = lock(&self.state);
            if state
                .playback
                .report_with_buffering(&playback, buffering, now)
            {
                write(&self.main, &mut state, now);
            }
            Ok(())
        }

        /// Shows a new item, without artwork until its cover has loaded on a thread of its own.
        /// `cover_url` is a plain path to an image file on iOS.
        pub fn set_metadata(&mut self, metadata: MediaMetadata<'_>) -> Result<(), Error> {
            let now = Instant::now();
            let generation = {
                let mut state = lock(&self.state);
                state.title = metadata.title.map(str::to_owned);
                state.artist = metadata.artist.map(str::to_owned);
                state.album = metadata.album.map(str::to_owned);
                state.duration = metadata.duration;
                state.image = None;
                state.generation = state.generation.wrapping_add(1);
                state.playback.new_item(now);
                write(&self.main, &mut state, now);
                state.generation
            };
            if let Some(path) = metadata.cover_url {
                load_artwork(
                    Arc::clone(&self.state),
                    Arc::clone(&self.main),
                    path.to_owned(),
                    generation,
                );
            }
            Ok(())
        }
    }

    impl Drop for MediaControls {
        fn drop(&mut self) {
            let _ = self.detach();
        }
    }

    /// Queues a write of the state at `now` for the main thread. The caller holds the state's
    /// lock, so writes are queued in the order they were decided, and the main queue runs them in
    /// that order.
    fn write(main: &Arc<OnMain>, state: &mut State, now: Instant) {
        // While a host holds Now Playing, Rune shows nothing over it.
        if state.yielded {
            return;
        }
        let info = state.info(now);
        let main = Arc::clone(main);
        on_main(move |mtm| main.get(mtm).borrow_mut().write(info));
    }

    impl MainState {
        fn attach(&mut self, handler: &Handler) {
            // SAFETY: `sharedCommandCenter` returns the process's command center, and its command
            // getters only read.
            let (center, commands) = unsafe {
                let center = MPRemoteCommandCenter::sharedCommandCenter();
                let commands = [
                    (center.playCommand(), MediaControlEvent::Play),
                    (center.pauseCommand(), MediaControlEvent::Pause),
                    (center.togglePlayPauseCommand(), MediaControlEvent::Toggle),
                    (center.nextTrackCommand(), MediaControlEvent::Next),
                    (center.previousTrackCommand(), MediaControlEvent::Previous),
                ];
                (center, commands)
            };
            for (command, event) in commands {
                let handler = Arc::clone(handler);
                let block = RcBlock::new(move |_: NonNull<MPRemoteCommandEvent>| {
                    debug!("Remote command: {event:?}");
                    send(&handler, event.clone());
                    MPRemoteCommandHandlerStatus::Success
                });
                self.add(command, &block);
            }

            let handler = Arc::clone(handler);
            let block = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
                debug!("Remote command: change the playback position");
                // SAFETY: the command passes a live event for the length of the call.
                let event = unsafe { event.as_ref() };
                match event.downcast_ref::<MPChangePlaybackPositionCommandEvent>() {
                    Some(event) => {
                        // SAFETY: `positionTime` is a read-only property of the event.
                        let seconds = unsafe { event.positionTime() };
                        match Duration::try_from_secs_f64(seconds.max(0.0)) {
                            Ok(position) => send(
                                &handler,
                                MediaControlEvent::SetPosition(MediaPosition(position)),
                            ),
                            Err(e) => warn!("The lock screen asked for position {seconds}: {e}"),
                        }
                    }
                    None => error!("The position command sent another event: {event:?}"),
                }
                MPRemoteCommandHandlerStatus::Success
            });
            // SAFETY: as above.
            let command = unsafe { center.changePlaybackPositionCommand() };
            self.add(Retained::into_super(command), &block);
        }

        /// Adds `handler` to `command` and enables it.
        fn add(
            &mut self,
            command: Retained<MPRemoteCommand>,
            handler: &RcBlock<
                dyn Fn(NonNull<MPRemoteCommandEvent>) -> MPRemoteCommandHandlerStatus,
            >,
        ) {
            // SAFETY: the command copies the block, which returns a status for every event.
            let target = unsafe { command.addTargetWithHandler(handler) };
            // SAFETY: `enabled` is a plain property of the command.
            unsafe { command.setEnabled(true) };
            self.targets.push((command, target));
        }

        fn detach(&mut self) {
            for (command, target) in self.targets.drain(..) {
                // SAFETY: the target is the one this command returned from
                // `addTargetWithHandler:`.
                unsafe {
                    command.removeTarget(Some(&target));
                    command.setEnabled(false);
                }
            }
        }

        /// Removes the targets that `attach` added, leaving their commands enabled, and clears
        /// the center's dictionary.
        fn yield_commands(&mut self) {
            for (command, target) in self.targets.drain(..) {
                // SAFETY: the target is the one this command returned from
                // `addTargetWithHandler:`.
                unsafe { command.removeTarget(Some(&target)) };
            }
            self.artwork = None;
            // SAFETY: `defaultCenter` returns the process's center, and no dictionary clears it.
            unsafe { MPNowPlayingInfoCenter::defaultCenter().setNowPlayingInfo(None) };
        }

        /// Sets the whole dictionary on the center.
        fn write(&mut self, info: Info) {
            let artwork = match info.image {
                Some(image) => Some(self.artwork(image)),
                None => {
                    self.artwork = None;
                    None
                }
            };
            let dictionary = NSMutableDictionary::<NSString, AnyObject>::new();
            // SAFETY: these are constants of the MediaPlayer framework, which is linked.
            let (title, artist, album, duration, artwork_key, elapsed_key, rate_key) = unsafe {
                (
                    MPMediaItemPropertyTitle,
                    MPMediaItemPropertyArtist,
                    MPMediaItemPropertyAlbumTitle,
                    MPMediaItemPropertyPlaybackDuration,
                    MPMediaItemPropertyArtwork,
                    MPNowPlayingInfoPropertyElapsedPlaybackTime,
                    MPNowPlayingInfoPropertyPlaybackRate,
                )
            };
            for (key, value) in [
                (title, &info.title),
                (artist, &info.artist),
                (album, &info.album),
            ] {
                if let Some(value) = value {
                    dictionary.insert(key, &*NSString::from_str(value));
                }
            }
            if let Some(value) = info.duration {
                dictionary.insert(duration, &*NSNumber::new_f64(value.as_secs_f64()));
            }
            if let Some(value) = &artwork {
                dictionary.insert(artwork_key, &**value);
            }
            dictionary.insert(elapsed_key, &*NSNumber::new_f64(info.elapsed.as_secs_f64()));
            dictionary.insert(rate_key, &*NSNumber::new_f64(info.rate));
            // SAFETY: `defaultCenter` returns the process's center. The dictionary maps
            // MediaPlayer's keys to values of the types their docs give, and the center copies
            // it.
            unsafe {
                MPNowPlayingInfoCenter::defaultCenter().setNowPlayingInfo(Some(&dictionary));
            }
        }

        /// The artwork object for `image`, made by the first write that shows it.
        fn artwork(&mut self, image: Retained<UIImage>) -> Retained<MPMediaItemArtwork> {
            if let Some((shown, artwork)) = &self.artwork
                && ptr::eq(Retained::as_ptr(shown), Retained::as_ptr(&image))
            {
                return artwork.clone();
            }
            // SAFETY: `UIImage` is sendable, and an image's size does not change.
            let size = unsafe { image.size() };
            let shown = image.clone();
            let handler = RcBlock::new(move |_: CGSize| NonNull::from(&*image));
            // SAFETY: objc2-media-player generates `initWithBoundsSize:requestHandler:` for macOS
            // only, where the handler returns an `NSImage`, so the message is sent by hand. It is
            // the designated initializer (iOS 10), sent to a new artwork with the image's size and
            // a handler that returns a `UIImage`, as iOS expects: the image, which the handler
            // owns for as long as the artwork keeps it.
            let artwork: Retained<MPMediaItemArtwork> = unsafe {
                msg_send![
                    MPMediaItemArtwork::alloc(),
                    initWithBoundsSize: size,
                    requestHandler: &*handler,
                ]
            };
            self.artwork = Some((shown, artwork.clone()));
            artwork
        }
    }

    fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
        state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send<F: Fn(MediaControlEvent) + ?Sized>(handler: &Mutex<F>, event: MediaControlEvent) {
        let handler = handler.lock().unwrap_or_else(PoisonError::into_inner);
        handler(event);
    }

    /// Maximum pixel dimension (width or height) for lock screen artwork.
    const MAX_ARTWORK_DIMENSION: f64 = 600.0;

    struct ArtworkJob {
        state: Arc<Mutex<State>>,
        main: Arc<OnMain>,
        path: String,
        generation: u64,
    }

    struct ArtworkQueue {
        pending: Mutex<Option<ArtworkJob>>,
        notify: Condvar,
    }

    /// Returns the lazily-spawned process-wide artwork worker queue.
    fn artwork_queue() -> Option<&'static Arc<ArtworkQueue>> {
        static QUEUE: OnceLock<Option<Arc<ArtworkQueue>>> = OnceLock::new();
        QUEUE
            .get_or_init(|| {
                let queue = Arc::new(ArtworkQueue {
                    pending: Mutex::new(None),
                    notify: Condvar::new(),
                });
                let worker = Arc::clone(&queue);
                let spawned = thread::Builder::new()
                    .name("now-playing-artwork".into())
                    .spawn(move || run_artwork_worker(worker));
                match spawned {
                    Ok(_) => Some(queue),
                    Err(e) => {
                        error!("Failed to start loading the Now Playing artwork: {e}");
                        None
                    }
                }
            })
            .as_ref()
    }

    fn run_artwork_worker(queue: Arc<ArtworkQueue>) {
        loop {
            let job = {
                let mut pending = queue.pending.lock().unwrap_or_else(PoisonError::into_inner);
                loop {
                    if let Some(job) = pending.take() {
                        break job;
                    }
                    pending = queue
                        .notify
                        .wait(pending)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            // Skip disk read and decode if newer metadata arrived before we started.
            if lock(&job.state).generation != job.generation {
                continue;
            }
            let Some(image) = image(&job.path) else {
                continue;
            };
            let mut state = lock(&job.state);
            if state.generation == job.generation {
                state.image = Some(image);
                write(&job.main, &mut state, Instant::now());
            }
        }
    }

    /// Enqueues the cover at `path` for the persistent artwork worker thread.
    /// A pending job that has not started yet is overwritten so rapid skips coalesce.
    fn load_artwork(state: Arc<Mutex<State>>, main: Arc<OnMain>, path: String, generation: u64) {
        let Some(queue) = artwork_queue() else {
            return;
        };
        let mut pending = queue.pending.lock().unwrap_or_else(PoisonError::into_inner);
        *pending = Some(ArtworkJob {
            state,
            main,
            path,
            generation,
        });
        queue.notify.notify_one();
    }

    /// Returns a downsampled copy of `image` whose longest edge is at most
    /// `MAX_ARTWORK_DIMENSION` pixels, preserving aspect ratio.
    fn downsample_image(image: Retained<UIImage>) -> Retained<UIImage> {
        // SAFETY: `UIImage` is sendable, and an image's size does not change.
        let size = unsafe { image.size() };
        let max_edge = size.width.max(size.height);
        if !max_edge.is_finite() || max_edge <= MAX_ARTWORK_DIMENSION {
            return image;
        }
        let scale = MAX_ARTWORK_DIMENSION / max_edge;
        let target = CGSize::new(
            (size.width * scale).round().max(1.0),
            (size.height * scale).round().max(1.0),
        );
        // SAFETY: `imageByPreparingThumbnailOfSize:` is available on iOS 15+ (the app's
        // deployment target) and returns a nullable `UIImage *` decoded at the target size.
        let thumbnail: Option<Retained<UIImage>> =
            unsafe { msg_send![&*image, imageByPreparingThumbnailOfSize: target] };
        thumbnail.unwrap_or(image)
    }

    /// The image in the file at `path`, downsampled to `MAX_ARTWORK_DIMENSION`, or none if the
    /// file cannot be read as an image.
    fn image(path: &str) -> Option<Retained<UIImage>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) => {
                warn!("Failed to read the Now Playing artwork {path:?}: {e}");
                return None;
            }
        };
        let image = UIImage::imageWithData(&NSData::with_bytes(&bytes));
        if image.is_none() {
            warn!("The Now Playing artwork {path:?} is not an image");
        }
        image.map(downsample_image)
    }
}
