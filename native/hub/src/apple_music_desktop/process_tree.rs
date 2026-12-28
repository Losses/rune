//! Zero-orphan process tree manager and serialized single-profile state machine.
//!
//! - Linux: dedicated supervisor-lifetime OS spawner thread + `setpgid(0, 0)` +
//!   `prctl(PR_SET_PDEATHSIG, SIGTERM)` + `getppid()` race guard.
//! - macOS: dedicated OS spawner thread + `setpgid(0, 0)` + `-pgid` `SIGTERM -> SIGKILL` cleanup.
//! - Async callers use `spawn_async`, `stop_async`, and `transition_async` so Tokio worker threads
//!   never block on `mpsc::recv()`, `thread::sleep()`, or `child.wait()`.

#[cfg(not(unix))]
use std::time::Duration;

/// Serialized lifecycle mode for the dedicated Apple Music browser profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ProfileMode {
    #[default]
    Stopped,
    HeadlessPlaying,
    InteractiveAuth,
}

#[cfg(unix)]
mod unix_impl {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use tokio::sync::oneshot;

    use super::ProfileMode;

    enum SpawnReply {
        #[cfg(test)]
        Sync(mpsc::Sender<io::Result<Child>>),
        Async(oneshot::Sender<io::Result<Child>>),
    }

    struct SpawnRequest {
        command: Command,
        reply: SpawnReply,
    }

    /// Long-lived OS thread owning all browser `fork()` calls so Linux `PR_SET_PDEATHSIG`
    /// stays bound to the supervisor's lifetime instead of a short-lived worker thread.
    pub(crate) struct DedicatedSpawnerThread {
        tx: Option<mpsc::Sender<SpawnRequest>>,
        handle: Option<JoinHandle<()>>,
    }

    impl DedicatedSpawnerThread {
        /// Starts the dedicated spawner thread.
        pub(crate) fn start() -> io::Result<Self> {
            let (tx, rx) = mpsc::channel::<SpawnRequest>();
            let handle = thread::Builder::new()
                .name("apple-music-spawner".to_owned())
                .spawn(move || {
                    while let Ok(req) = rx.recv() {
                        let res = spawn_in_own_process_group(req.command);
                        match req.reply {
                            #[cfg(test)]
                            SpawnReply::Sync(sender) => {
                                let _ = sender.send(res);
                            }
                            SpawnReply::Async(sender) => {
                                let _ = sender.send(res);
                            }
                        }
                    }
                })?;
            Ok(Self {
                tx: Some(tx),
                handle: Some(handle),
            })
        }

        /// Spawns `command` inside its own process group without blocking the caller thread.
        pub(crate) async fn spawn_async(&self, command: Command) -> io::Result<ProcessTreeGuard> {
            let tx = self
                .tx
                .as_ref()
                .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "spawner stopped"))?;
            let (reply_tx, reply_rx) = oneshot::channel();
            tx.send(SpawnRequest {
                command,
                reply: SpawnReply::Async(reply_tx),
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "spawner exited"))?;
            let child = reply_rx.await.map_err(|_| {
                io::Error::new(io::ErrorKind::BrokenPipe, "spawner dropped reply")
            })??;
            let pid = child.id() as libc::pid_t;
            Ok(ProcessTreeGuard {
                child: Some(child),
                pgid: pid,
                stopped: false,
            })
        }

        /// Synchronous spawn helper for unit tests.
        #[cfg(test)]
        pub(crate) fn spawn(&self, command: Command) -> io::Result<ProcessTreeGuard> {
            let tx = self
                .tx
                .as_ref()
                .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "spawner stopped"))?;
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send(SpawnRequest {
                command,
                reply: SpawnReply::Sync(reply_tx),
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "spawner exited"))?;
            let child = reply_rx.recv().map_err(|_| {
                io::Error::new(io::ErrorKind::BrokenPipe, "spawner dropped reply")
            })??;
            let pid = child.id() as libc::pid_t;
            Ok(ProcessTreeGuard {
                child: Some(child),
                pgid: pid,
                stopped: false,
            })
        }
    }

    impl Drop for DedicatedSpawnerThread {
        fn drop(&mut self) {
            self.tx.take();
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn spawn_in_own_process_group(mut command: Command) -> io::Result<Child> {
        #[cfg(target_os = "linux")]
        let expected_parent_pid = unsafe { libc::getpid() };

        // SAFETY: only async-signal-safe syscalls execute inside `pre_exec`.
        unsafe {
            command.pre_exec(move || {
                if libc::setpgid(0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() != expected_parent_pid {
                        libc::_exit(1);
                    }
                }
                Ok(())
            });
        }
        command.spawn()
    }

    /// Owns a spawned browser process group and guarantees `-pgid` shutdown and reaping.
    pub(crate) struct ProcessTreeGuard {
        child: Option<Child>,
        pgid: libc::pid_t,
        stopped: bool,
    }

    impl ProcessTreeGuard {
        #[cfg(test)]
        pub(crate) fn pgid(&self) -> i32 {
            self.pgid
        }

        /// Non-blocking check returning `true` once the leader process has exited.
        pub(crate) fn try_exited(&mut self) -> bool {
            let Some(child) = self.child.as_mut() else {
                return true;
            };
            matches!(child.try_wait(), Ok(Some(_)) | Err(_))
        }

        /// Sends `SIGTERM` to `-pgid`, waits up to `grace`, then escalates to `SIGKILL`
        /// and reaps the leader child process.
        pub(crate) fn shutdown(&mut self, grace: Duration) -> io::Result<()> {
            if self.stopped {
                return Ok(());
            }
            self.stopped = true;
            let pgid = self.pgid;

            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }

            let deadline = Instant::now() + grace;
            while Instant::now() < deadline {
                if let Some(child) = self.child.as_mut() {
                    let _ = child.try_wait();
                }
                if !group_has_live_members(pgid) {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }

            if group_has_live_members(pgid) {
                unsafe {
                    libc::kill(-pgid, libc::SIGKILL);
                }
            }

            if let Some(mut child) = self.child.take() {
                let _ = child.wait();
            }

            let kill_deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < kill_deadline && group_has_live_members(pgid) {
                thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        }
    }

    impl Drop for ProcessTreeGuard {
        fn drop(&mut self) {
            if !self.stopped {
                let _ = self.shutdown(Duration::from_millis(300));
            }
        }
    }

    pub(crate) fn group_has_live_members(pgid: libc::pid_t) -> bool {
        let rc = unsafe { libc::kill(-pgid, 0) };
        if rc == 0 {
            true
        } else {
            io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }

    /// Serialized single-profile owner transitioning between `Stopped`, `HeadlessPlaying`,
    /// and `InteractiveAuth`.
    pub(crate) struct ProfileController {
        #[cfg(test)]
        mode: ProfileMode,
        guard: Option<ProcessTreeGuard>,
    }

    impl ProfileController {
        pub(crate) fn new() -> Self {
            Self {
                #[cfg(test)]
                mode: ProfileMode::Stopped,
                guard: None,
            }
        }

        #[cfg(test)]
        pub(crate) fn mode(&self) -> ProfileMode {
            self.mode
        }

        /// Non-blocking check returning `true` when no browser process is running or the leader
        /// process has already exited.
        pub(crate) fn try_exited(&mut self) -> bool {
            match self.guard.as_mut() {
                Some(guard) => guard.try_exited(),
                None => true,
            }
        }

        /// Stops any running browser process group on a blocking thread and transitions to `Stopped`.
        pub(crate) async fn stop_async(&mut self, grace: Duration) -> io::Result<()> {
            #[cfg(test)]
            {
                self.mode = ProfileMode::Stopped;
            }
            if let Some(mut guard) = self.guard.take() {
                tokio::task::spawn_blocking(move || guard.shutdown(grace))
                    .await
                    .map_err(io::Error::other)??;
            }
            Ok(())
        }

        /// Gracefully exits any prior process before launching `command` asynchronously.
        pub(crate) async fn transition_async(
            &mut self,
            spawner: &DedicatedSpawnerThread,
            target_mode: ProfileMode,
            command: Command,
            grace: Duration,
        ) -> io::Result<()> {
            self.stop_async(grace).await?;
            if target_mode == ProfileMode::Stopped {
                return Ok(());
            }
            let guard = spawner.spawn_async(command).await?;
            self.guard = Some(guard);
            #[cfg(test)]
            {
                self.mode = target_mode;
            }
            Ok(())
        }

        /// Synchronous stop helper (used in `Drop` and sync unit tests).
        pub(crate) fn stop(&mut self, grace: Duration) -> io::Result<()> {
            if let Some(mut guard) = self.guard.take() {
                guard.shutdown(grace)?;
            }
            #[cfg(test)]
            {
                self.mode = ProfileMode::Stopped;
            }
            Ok(())
        }
    }

    impl Drop for ProfileController {
        fn drop(&mut self) {
            let _ = self.stop(Duration::from_millis(300));
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) use unix_impl::group_has_live_members;
#[cfg(unix)]
pub(crate) use unix_impl::{DedicatedSpawnerThread, ProfileController};

#[cfg(not(unix))]
pub(crate) struct DedicatedSpawnerThread;

#[cfg(not(unix))]
impl DedicatedSpawnerThread {
    pub(crate) fn start() -> std::io::Result<Self> {
        Ok(Self)
    }
}

#[cfg(not(unix))]
pub(crate) struct ProfileController {
    mode: ProfileMode,
}

#[cfg(not(unix))]
impl ProfileController {
    pub(crate) fn new() -> Self {
        Self {
            mode: ProfileMode::Stopped,
        }
    }

    #[cfg(test)]
    pub(crate) fn mode(&self) -> ProfileMode {
        self.mode
    }

    pub(crate) fn try_exited(&mut self) -> bool {
        true
    }

    pub(crate) async fn stop_async(&mut self, _grace: Duration) -> std::io::Result<()> {
        self.mode = ProfileMode::Stopped;
        Ok(())
    }

    #[allow(dead_code)]
    pub(crate) fn stop(&mut self, _grace: Duration) -> std::io::Result<()> {
        self.mode = ProfileMode::Stopped;
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn unique_tmp_file(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "rune-am-{label}-{}-{nanos}.pids",
            std::process::id()
        ))
    }

    #[test]
    fn process_group_shutdown_kills_stubborn_grandchild() {
        let spawner = DedicatedSpawnerThread::start().unwrap();
        let pid_file = unique_tmp_file("pgid");
        let script = format!(
            "trap '' TERM; \
             (trap '' TERM; sleep 60) & \
             c1=$!; \
             sleep 60 & \
             c2=$!; \
             printf '%s %s %s\\n' $$ $c1 $c2 > '{}'; \
             wait",
            pid_file.display()
        );
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(script);
        let mut guard = spawner.spawn(cmd).unwrap();
        let pgid = guard.pgid();

        let deadline = Instant::now() + Duration::from_secs(3);
        let content = loop {
            if let Ok(s) = fs::read_to_string(&pid_file)
                && s.split_whitespace().count() >= 3
            {
                break s;
            }
            assert!(Instant::now() < deadline, "timed out waiting for pid file");
            std::thread::sleep(Duration::from_millis(20));
        };
        let pids: Vec<i32> = content
            .split_whitespace()
            .map(|s| s.parse::<i32>().unwrap())
            .collect();
        for &pid in &pids {
            assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        }

        guard.shutdown(Duration::from_millis(200)).unwrap();
        assert!(!group_has_live_members(pgid));
        let _ = fs::remove_file(&pid_file);
    }

    #[tokio::test]
    async fn profile_controller_serializes_async_mode_transitions() {
        let spawner = DedicatedSpawnerThread::start().unwrap();
        let mut controller = ProfileController::new();
        assert_eq!(controller.mode(), ProfileMode::Stopped);

        let mut cmd1 = Command::new("/bin/sh");
        cmd1.args(["-c", "sleep 60"]);
        controller
            .transition_async(
                &spawner,
                ProfileMode::HeadlessPlaying,
                cmd1,
                Duration::from_millis(150),
            )
            .await
            .unwrap();
        assert_eq!(controller.mode(), ProfileMode::HeadlessPlaying);

        let mut cmd2 = Command::new("/bin/sh");
        cmd2.args(["-c", "sleep 60"]);
        controller
            .transition_async(
                &spawner,
                ProfileMode::InteractiveAuth,
                cmd2,
                Duration::from_millis(150),
            )
            .await
            .unwrap();
        assert_eq!(controller.mode(), ProfileMode::InteractiveAuth);

        controller
            .stop_async(Duration::from_millis(150))
            .await
            .unwrap();
        assert_eq!(controller.mode(), ProfileMode::Stopped);
    }
}
