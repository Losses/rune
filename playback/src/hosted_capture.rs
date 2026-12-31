//! Captures the sound of the tracks that a platform's own player plays ([`crate::hosted`]), so
//! that the visualizer and the realtime spectrum can follow them as they follow the player's own.
//!
//! The platform player renders in a process of its own, which also other apps may have one of. So
//! capturing means finding the process that plays this app's track, and listening to that one
//! only. When it is not clear which one it is, nothing is captured.
//!
//! The player calls [`HostedCapture`], which never waits. A thread of its own does everything that
//! may: the system's calls, one of which can last until the user answers a permission prompt. The
//! samples go straight from the system's callback to the visualizer's ring and the spectrum
//! analyzer. They pass a gate that the player closes itself, so that nothing arrives once a track
//! of its own takes over, however long the thread takes to stop the capture.

#[cfg(target_os = "macos")]
mod macos;

use std::any::Any;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Result;
use log::{error, info, warn};
use rodio::{ChannelCount, SampleRate};

use crate::hosted::{CaptureProblem, HostedCaptureState};
use crate::pcm_tap::{PcmTap, PcmTapWriter};
use crate::realtime_fft::{FftFeed, FftWriter};

/// How often the thread looks at the processes while a track is to be captured.
const POLL: Duration = Duration::from_millis(250);
/// How long the process that was the host's before may stay away until another one can be the host's.
const RETURN_LIMIT: Duration = Duration::from_secs(2);
/// How long the track's process may stay unfound before that counts as a problem.
const FIND_LIMIT: Duration = Duration::from_secs(5);
/// How long only zeros may arrive before the capture counts as silent.
const SILENCE_LIMIT: Duration = Duration::from_secs(5);
/// How long the host must not have played for the processes that still play to be other apps'. The
/// host's own process goes on for a moment after a pause.
const QUIET_BEFORE_START: Duration = Duration::from_secs(2);
/// The lowest volume whose effect is undone in full. Below it the sound stays quieter, as a volume
/// near 0 would be divided by.
const LOWEST_GAIN: f32 = 0.05;
/// How old a request to note the playing processes may get before the host may have started.
const NOTE_LIMIT: Duration = Duration::from_millis(100);

/// A process that may render the host's tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlayerProcess {
    /// The system's id of the process as an audio object, which it may give out again.
    pub object: u32,
    pub pid: i32,
}

/// The system's side of the capture. Only the capture's thread calls it, and the one that waits
/// for the user's answer.
pub(crate) trait CapturePlatform: Send + Sync {
    /// The platform player's processes that play sound right now.
    fn playing(&self) -> Result<Vec<PlayerProcess>>;
    /// Copies what `process` plays to `sink` until the returned value is dropped.
    fn capture(&self, process: PlayerProcess, sink: CaptureSink) -> Result<Box<dyn Any + Send>>;
    /// Has the system ask the user for the permission to capture, unless they answered before.
    /// Listens to nothing. It may last until they answer, and does not tell what they said.
    fn ask_permission(&self) -> Result<()>;
}

/// The capture this system offers, if it does.
pub(crate) fn platform() -> Option<Box<dyn CapturePlatform>> {
    #[cfg(target_os = "macos")]
    return macos::platform();
    #[cfg(not(target_os = "macos"))]
    None
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the player lets through, and what came.
struct Gate {
    /// The stretch of capturing whose samples are let through, if any are. Each time the gate opens
    /// is a stretch of its own, so that a capture that still ends does not reach the next one.
    open: Option<u64>,
    /// The volume that the samples were scaled by.
    gain: f32,
    /// Counts the tracks, so that each starts anew for the visualizer and the spectrum.
    track: u64,
    /// Whether anything but zeros arrived since the thread last looked.
    sounded: bool,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            open: None,
            gain: 1.0,
            track: 0,
            sounded: false,
        }
    }
}

/// Where the samples of a capture go.
pub(crate) struct CaptureSink {
    gate: Arc<Mutex<Gate>>,
    /// The stretch that the capture was started for.
    stretch: u64,
    pcm_tap: Arc<PcmTap>,
    fft: FftFeed,
    channels: ChannelCount,
    sample_rate: SampleRate,
    /// The writers, and the track they were made for.
    writers: Option<(u64, PcmTapWriter, FftWriter)>,
    /// The samples as they were before the volume.
    scaled: Vec<f32>,
}

impl CaptureSink {
    /// The format of the samples, to be set before the first ones arrive.
    pub fn set_format(&mut self, channels: ChannelCount, sample_rate: SampleRate) {
        self.channels = channels;
        self.sample_rate = sample_rate;
        self.writers = None;
    }

    /// Takes interleaved samples that start at a frame boundary.
    ///
    /// The gate stays locked throughout, so that a player that closes it can start a source of
    /// its own right after.
    pub fn write(&mut self, samples: &[f32]) {
        let mut gate = lock(&self.gate);
        if gate.open != Some(self.stretch) {
            return;
        }
        gate.sounded |= samples.iter().any(|&sample| sample != 0.0);
        let current = matches!(&self.writers, Some((track, ..)) if *track == gate.track);
        if !current {
            self.writers = Some((
                gate.track,
                self.pcm_tap.begin(self.channels, self.sample_rate),
                self.fft.begin(self.channels, self.sample_rate),
            ));
        }
        let Some((_, pcm, fft)) = &self.writers else {
            return;
        };
        // At volume 0 there is nothing to undo, only sound from before the volume went down.
        let samples = if gate.gain == 1.0 || gate.gain == 0.0 {
            samples
        } else {
            let scale = gate.gain.max(LOWEST_GAIN).recip();
            self.scaled.clear();
            // The host takes a new volume a moment later than the gate, and the sound in between
            // must not come out louder than music can be.
            self.scaled.extend(
                samples
                    .iter()
                    .map(|sample| (sample * scale).clamp(-1.0, 1.0)),
            );
            &self.scaled
        };
        pcm.write(samples);
        fft.write(samples);
    }
}

/// The hosted track that its host plays right now, as the host reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostedSound<'a> {
    pub host: &'a str,
    pub key: &'a str,
    /// Where the track stands in the host's queue, and the batch that put it there.
    pub index: u32,
    pub revision: u64,
    /// The batch that last told the host to play the track it has.
    pub start: u64,
}

/// What the thread is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Demand {
    Off,
    Idle,
    /// The host plays and something wants its sound. Without `audible` it plays at volume 0.
    Capture {
        audible: bool,
        stretch: u64,
    },
}

enum Message {
    Demand(Demand),
    /// The host is about to start: note which processes play already.
    Starting(Instant),
    /// The host plays another track, or was told to play again, which is a new try for what failed
    /// before.
    Track,
    /// The user is there to answer whether this app may capture.
    AskPermission,
}

type Report = Arc<dyn Fn(HostedCaptureState) + Send + Sync>;

/// The player's side of the capture. Nothing here waits for the system.
pub(crate) struct HostedCapture {
    /// Until the thread takes it over.
    platform: Option<Box<dyn CapturePlatform>>,
    thread: Option<Sender<Message>>,
    report: Report,
    pcm_tap: Arc<PcmTap>,
    gate: Arc<Mutex<Gate>>,
    /// The host whose tracks are captured, while the capture is switched on.
    host: Option<String>,
    demand: Demand,
    /// Counts the times the gate opened.
    stretch: u64,
    /// The key, index, revision and start of the last sound.
    track: Option<(String, u32, u64, u64)>,
    last_played: Option<Instant>,
    /// What the gate was last told.
    gain: f32,
}

impl HostedCapture {
    pub fn new(
        platform: Option<Box<dyn CapturePlatform>>,
        pcm_tap: Arc<PcmTap>,
        report: Report,
    ) -> Self {
        Self {
            platform,
            thread: None,
            report,
            pcm_tap,
            gate: Arc::default(),
            host: None,
            demand: Demand::Off,
            stretch: 0,
            track: None,
            last_played: None,
            gain: 1.0,
        }
    }

    /// Captures the tracks of `host` from now on, or nothing. The capture itself starts with
    /// [`Self::update`]. Does nothing on a system that cannot capture.
    pub fn set_host(&mut self, host: Option<String>, fft: impl FnOnce() -> FftFeed) {
        if self.host == host {
            return;
        }
        if host.is_some() && self.thread.is_none() {
            let Some(platform) = self.platform.take() else {
                return;
            };
            let (sender, messages) = mpsc::channel();
            let worker = Worker {
                platform: Arc::from(platform),
                asking: None,
                report: Arc::clone(&self.report),
                gate: Arc::clone(&self.gate),
                pcm_tap: Arc::clone(&self.pcm_tap),
                fft: fft(),
                finder: Finder::default(),
                demand: Demand::Off,
                since: None,
                running: None,
                failed: None,
                sound: Sound::default(),
                state: HostedCaptureState::Off,
                problem_told: false,
            };
            // Not joined: it may be waiting for the user, and it ends once the sender is gone.
            if let Err(error) = thread::Builder::new()
                .name("rune-hosted-capture".to_owned())
                .spawn(move || worker.run(&messages))
            {
                error!("Failed to start the capture of hosted tracks: {error}");
                (self.report)(HostedCaptureState::Unavailable(CaptureProblem::Failed(
                    error.to_string(),
                )));
                return;
            }
            self.thread = Some(sender);
        }
        self.close();
        self.track = None;
        self.last_played = None;
        let demand = if host.is_some() {
            Demand::Idle
        } else {
            Demand::Off
        };
        self.host = host;
        self.demand(demand);
    }

    /// Has the system ask for its permission now, while the capture is switched on, instead of when
    /// the first track plays.
    pub fn ask_permission(&self) {
        if self.host.is_some() {
            self.send(Message::AskPermission);
        }
    }

    /// A batch that starts `host` is about to be sent.
    pub fn host_starts(&self, host: &str) {
        let quiet = self
            .last_played
            .is_none_or(|played| played.elapsed() >= QUIET_BEFORE_START);
        if quiet && self.host.as_deref() == Some(host) {
            self.send(Message::Starting(Instant::now()));
        }
    }

    /// Follows the player: `sound` is the hosted track that plays, `wanted` says whether anything
    /// uses its samples, and `gain` is the volume that the host scales them by.
    pub fn update(&mut self, sound: Option<HostedSound>, wanted: bool, gain: f32) {
        let Some(host) = self.host.as_deref() else {
            return;
        };
        let sound = sound.filter(|sound| sound.host == host);
        if let Some(sound) = sound {
            self.last_played = Some(Instant::now());
            let same = self
                .track
                .as_ref()
                .is_some_and(|(key, index, revision, start)| {
                    key == sound.key
                        && *index == sound.index
                        && *revision == sound.revision
                        && *start == sound.start
                });
            if !same {
                self.track = Some((
                    sound.key.to_owned(),
                    sound.index,
                    sound.revision,
                    sound.start,
                ));
                lock(&self.gate).track += 1;
                self.send(Message::Track);
            }
        }
        let capture = sound.is_some() && wanted;
        let open = matches!(self.demand, Demand::Capture { .. });
        if capture && !open {
            self.stretch += 1;
        }
        if capture != open || gain != self.gain {
            self.gain = gain;
            let mut gate = lock(&self.gate);
            gate.open = capture.then_some(self.stretch);
            gate.gain = gain;
        }
        self.demand(if capture {
            Demand::Capture {
                audible: gain > 0.0,
                stretch: self.stretch,
            }
        } else {
            Demand::Idle
        });
    }

    /// Lets no more samples through. Once this returns, a source of the player's own can start.
    pub fn close(&mut self) {
        lock(&self.gate).open = None;
        if matches!(self.demand, Demand::Capture { .. }) {
            self.demand(Demand::Idle);
        }
    }

    fn demand(&mut self, demand: Demand) {
        if self.demand != demand {
            self.demand = demand;
            self.send(Message::Demand(demand));
        }
    }

    fn send(&self, message: Message) {
        if let Some(thread) = &self.thread
            && thread.send(message).is_err()
        {
            warn!("The capture of hosted tracks has ended");
        }
    }
}

impl Drop for HostedCapture {
    fn drop(&mut self) {
        lock(&self.gate).open = None;
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Found {
    Process(PlayerProcess),
    None,
    Unclear,
}

/// Finds the process that plays this app's hosted track.
#[derive(Default)]
struct Finder {
    /// The process it was the last time. It stays this app's for as long as it exists.
    known: Option<PlayerProcess>,
    /// Those that played before the host last started, which are taken for other apps'. The host's
    /// own can be among them when it still ran from before, so the next start replaces them.
    before: Vec<PlayerProcess>,
    /// Those that played beside the host's own, which are other apps' for certain. One that only
    /// paused must not be taken for the host's later, so they are kept.
    beside: Vec<PlayerProcess>,
}

impl Finder {
    /// Looks among the processes that play, `waited` after the host reported that it plays or
    /// after its process went away.
    fn find(&mut self, playing: &[PlayerProcess], waited: Duration) -> Found {
        if let Some(known) = self.known
            && playing.contains(&known)
        {
            return Found::Process(known);
        }
        let mut fresh = playing
            .iter()
            .filter(|process| !self.before.contains(process) && !self.beside.contains(process));
        match (fresh.next(), fresh.next()) {
            (None, _) => Found::None,
            (Some(_), Some(_)) => Found::Unclear,
            // The one that was the host's may only have paused its output.
            (Some(_), None) if self.known.is_some() && waited < RETURN_LIMIT => Found::None,
            (Some(&process), None) => {
                self.known = Some(process);
                Found::Process(process)
            }
        }
    }

    /// `process` is the host's, so all others that play now are not.
    fn note_beside(&mut self, process: PlayerProcess, playing: &[PlayerProcess]) {
        for other in playing {
            if *other != process && !self.beside.contains(other) {
                self.beside.push(*other);
            }
        }
    }
}

/// Tells music from a capture that only gives zeros.
#[derive(Default)]
struct Sound {
    zeros_since: Option<Instant>,
}

impl Sound {
    /// The state after another look, `sounded` telling whether sound came since the last one.
    fn state(
        &mut self,
        sounded: bool,
        audible: bool,
        now: Instant,
        state: &HostedCaptureState,
    ) -> HostedCaptureState {
        if sounded {
            self.zeros_since = None;
            return HostedCaptureState::Capturing;
        }
        // At volume 0 zeros tell nothing.
        if !audible {
            self.zeros_since = None;
        } else if now.duration_since(*self.zeros_since.get_or_insert(now)) >= SILENCE_LIMIT {
            return HostedCaptureState::Silent;
        }
        match state {
            HostedCaptureState::Capturing | HostedCaptureState::Silent => state.clone(),
            _ => HostedCaptureState::Waiting,
        }
    }
}

/// The capture's thread.
struct Worker {
    platform: Arc<dyn CapturePlatform>,
    /// Waits for the user to answer whether this app may capture.
    asking: Option<JoinHandle<()>>,
    report: Report,
    gate: Arc<Mutex<Gate>>,
    pcm_tap: Arc<PcmTap>,
    fft: FftFeed,
    finder: Finder,
    demand: Demand,
    /// Since when the host's process is looked for.
    since: Option<Instant>,
    running: Option<(PlayerProcess, Box<dyn Any + Send>)>,
    /// The process whose capture the system refused, and why. It is not tried again until the
    /// host plays anew or plays another track.
    failed: Option<(PlayerProcess, String)>,
    sound: Sound,
    state: HostedCaptureState,
    /// Whether a problem was told that nothing said since has taken back. Waiting and silence do not.
    problem_told: bool,
}

impl Worker {
    fn run(mut self, messages: &Receiver<Message>) {
        loop {
            let message = if matches!(self.demand, Demand::Capture { .. }) {
                match messages.recv_timeout(POLL) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match messages.recv() {
                    Ok(message) => Some(message),
                    Err(_) => return,
                }
            };
            // A system call may have taken long: only what is wanted now is started, but every end
            // counts, as a capture from before it must not go on.
            let mut ask = false;
            for message in message.into_iter().chain(messages.try_iter()) {
                match message {
                    Message::Demand(demand) => self.follow(demand),
                    Message::Starting(at) => self.note_before(at),
                    Message::Track => self.try_anew(),
                    Message::AskPermission => ask = true,
                }
            }
            if ask {
                self.ask_permission();
            }
            let state = match self.demand {
                Demand::Capture { audible, stretch } => {
                    let track = lock(&self.gate).track;
                    let state = self.capture(audible, stretch, Instant::now());
                    // The system may have taken long, and the next track, whose message is on the
                    // way, must not get the blame. That sound came is true for both.
                    let outdated = {
                        let gate = lock(&self.gate);
                        gate.open != Some(stretch)
                            || (gate.track != track && state != HostedCaptureState::Capturing)
                    };
                    if outdated {
                        continue;
                    }
                    state
                }
                Demand::Idle => HostedCaptureState::Waiting,
                Demand::Off => HostedCaptureState::Off,
            };
            self.enter(state);
        }
    }

    fn follow(&mut self, demand: Demand) {
        self.demand = demand;
        if matches!(demand, Demand::Capture { .. }) {
            return;
        }
        self.since = None;
        self.running = None;
        self.failed = None;
        self.sound = Sound::default();
        // Told even if capturing goes on at once, so that a problem that comes again is told again.
        if demand == Demand::Off {
            self.finder = Finder::default();
            self.enter(HostedCaptureState::Off);
        } else {
            self.enter(HostedCaptureState::Waiting);
        }
    }

    /// Forgets what stood in the way of the track before. A capture that runs goes on.
    fn try_anew(&mut self) {
        if self.running.is_none() {
            self.failed = None;
            self.since = None;
        }
        if self.problem_told {
            self.enter(HostedCaptureState::TryingAgain);
        }
    }

    /// Asks on a thread of its own, so that this one goes on noting which processes play. Without
    /// that, another app's could be taken for the host's once the user answered.
    fn ask_permission(&mut self) {
        if self.demand == Demand::Off || self.running.is_some() || self.is_asking() {
            return;
        }
        let platform = Arc::clone(&self.platform);
        let asking = thread::Builder::new()
            .name("rune-capture-permission".to_owned())
            .spawn(move || {
                if let Err(error) = platform.ask_permission() {
                    warn!("Failed to ask for the permission to capture: {error:#}");
                }
            });
        match asking {
            Ok(asking) => self.asking = Some(asking),
            Err(error) => warn!("Failed to ask for the permission to capture: {error}"),
        }
    }

    fn is_asking(&self) -> bool {
        self.asking
            .as_ref()
            .is_some_and(|asking| !asking.is_finished())
    }

    /// Notes the processes that play before the host starts. When it was asked for too long ago,
    /// the host's own could be among them, and what was known before stays.
    fn note_before(&mut self, at: Instant) {
        match self.platform.playing() {
            Ok(playing) if at.elapsed() <= NOTE_LIMIT => self.finder.before = playing,
            Ok(_) => {}
            Err(error) => warn!("Failed to list the playing processes: {error:#}"),
        }
    }

    fn capture(&mut self, audible: bool, stretch: u64, now: Instant) -> HostedCaptureState {
        let unavailable = HostedCaptureState::Unavailable;
        let playing = match self.platform.playing() {
            Ok(playing) => playing,
            Err(error) => {
                self.running = None;
                return unavailable(CaptureProblem::Failed(format!("{error:#}")));
            }
        };
        if let Some((process, _)) = &self.running {
            if playing.contains(process) {
                self.finder.note_beside(*process, &playing);
            } else {
                self.running = None;
                self.sound = Sound::default();
                self.since = None;
            }
        }
        if self.running.is_none() {
            let waited = now.duration_since(*self.since.get_or_insert(now));
            let process = match self.finder.find(&playing, waited) {
                Found::Process(process) => process,
                Found::None if waited < FIND_LIMIT => return HostedCaptureState::Waiting,
                Found::None => return unavailable(CaptureProblem::NoProcess),
                Found::Unclear => return unavailable(CaptureProblem::UnclearProcess),
            };
            // Another app's may be gone by the next look, and back later.
            self.finder.note_beside(process, &playing);
            if let Some((failed, reason)) = &self.failed
                && *failed == process
            {
                return unavailable(CaptureProblem::Failed(reason.clone()));
            }
            // The same question must not come up twice.
            if self.is_asking() {
                return HostedCaptureState::Waiting;
            }
            lock(&self.gate).sounded = false;
            let sink = CaptureSink {
                gate: Arc::clone(&self.gate),
                stretch,
                pcm_tap: Arc::clone(&self.pcm_tap),
                fft: self.fft.clone(),
                channels: ChannelCount::MIN,
                sample_rate: SampleRate::MIN,
                writers: None,
                scaled: Vec::new(),
            };
            match self.platform.capture(process, sink) {
                Ok(session) => self.running = Some((process, session)),
                Err(error) => {
                    let reason = format!("{error:#}");
                    self.failed = Some((process, reason.clone()));
                    return unavailable(CaptureProblem::Failed(reason));
                }
            }
            // The start may have waited for the user, and that is no silence of the music.
            return HostedCaptureState::Waiting;
        }
        let sounded = std::mem::take(&mut lock(&self.gate).sounded);
        self.sound.state(sounded, audible, now, &self.state)
    }

    fn enter(&mut self, state: HostedCaptureState) {
        if self.state == state {
            return;
        }
        match &state {
            HostedCaptureState::Unavailable(problem) => {
                warn!("Hosted tracks cannot be captured: {problem:?}");
            }
            state => info!("Capture of hosted tracks: {state:?}"),
        }
        match &state {
            HostedCaptureState::Unavailable(_) => self.problem_told = true,
            HostedCaptureState::Waiting | HostedCaptureState::Silent => {}
            HostedCaptureState::Off
            | HostedCaptureState::TryingAgain
            | HostedCaptureState::Capturing => self.problem_told = false,
        }
        self.state = state.clone();
        (self.report)(state);
    }
}

/// A system whose processes and samples a test decides.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    #[derive(Default)]
    pub struct System {
        pub playing: Vec<PlayerProcess>,
        /// Why it refuses to capture, if it does.
        pub refusal: Option<String>,
        /// What the next start waits for, as it does for the user's answer.
        pub answer: Option<Receiver<()>>,
        /// How often it was to ask for the permission.
        pub asked: usize,
        pub started: Vec<PlayerProcess>,
        pub ended: Vec<PlayerProcess>,
        /// How often the worker has asked which processes play.
        pub looks: u32,
        /// Where the samples of the latest capture go. It outlives the capture, as a callback
        /// that still runs does.
        pub sink: Option<CaptureSink>,
    }

    #[derive(Clone, Default)]
    pub struct FakePlatform(pub Arc<Mutex<System>>);

    struct Session(PlayerProcess, Arc<Mutex<System>>);

    impl Drop for Session {
        fn drop(&mut self) {
            lock(&self.1).ended.push(self.0);
        }
    }

    impl CapturePlatform for FakePlatform {
        fn playing(&self) -> Result<Vec<PlayerProcess>> {
            let mut system = lock(&self.0);
            system.looks += 1;
            Ok(system.playing.clone())
        }

        fn capture(
            &self,
            process: PlayerProcess,
            mut sink: CaptureSink,
        ) -> Result<Box<dyn Any + Send>> {
            let answer = {
                let mut system = lock(&self.0);
                system.started.push(process);
                system.answer.take()
            };
            if let Some(answer) = answer {
                answer.recv()?;
            }
            let mut system = lock(&self.0);
            if let Some(refusal) = &system.refusal {
                anyhow::bail!("{refusal}");
            }
            sink.set_format(
                ChannelCount::new(2).unwrap(),
                SampleRate::new(48_000).unwrap(),
            );
            system.sink = Some(sink);
            Ok(Box::new(Session(process, Arc::clone(&self.0))))
        }

        fn ask_permission(&self) -> Result<()> {
            let answer = {
                let mut system = lock(&self.0);
                system.asked += 1;
                system.answer.take()
            };
            if let Some(answer) = answer {
                answer.recv()?;
            }
            Ok(())
        }
    }

    impl FakePlatform {
        pub fn play(&self, playing: &[PlayerProcess]) {
            lock(&self.0).playing = playing.to_vec();
        }

        pub fn write(&self, samples: &[f32]) {
            lock(&self.0).sink.as_mut().unwrap().write(samples);
        }

        /// Waits until the capture's thread has done what `done` looks for.
        pub fn wait_until(&self, done: impl Fn(&System) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done(&lock(&self.0)) {
                assert!(Instant::now() < deadline, "the capture did not get there");
                thread::sleep(Duration::from_millis(5));
            }
        }

        /// Waits for the worker's first look at the processes, which notes what plays before the
        /// host starts. A process that starts playing before that look is taken for another app's.
        pub fn wait_first_look(&self) {
            self.wait_until(|system| system.looks > 0);
        }
    }

    pub fn process(number: u32) -> PlayerProcess {
        PlayerProcess {
            object: number,
            pid: i32::try_from(number).unwrap() + 1_000,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakePlatform, process};
    use super::*;
    use crate::realtime_fft::RealTimeFFT;

    const NOW: Duration = Duration::ZERO;
    const CAPTURE: Demand = Demand::Capture {
        audible: true,
        stretch: 1,
    };

    fn finder(others: &[PlayerProcess]) -> Finder {
        Finder {
            before: others.to_vec(),
            ..Finder::default()
        }
    }

    #[test]
    fn the_only_process_that_plays_is_the_hosts() {
        assert_eq!(
            finder(&[]).find(&[process(1)], NOW),
            Found::Process(process(1))
        );
        assert_eq!(finder(&[]).find(&[], FIND_LIMIT), Found::None);
    }

    #[test]
    fn a_process_that_played_before_is_never_the_hosts() {
        let mut finder = finder(&[process(1)]);
        assert_eq!(finder.find(&[process(1)], FIND_LIMIT), Found::None);
        assert_eq!(
            finder.find(&[process(1), process(2)], NOW),
            Found::Process(process(2))
        );
    }

    #[test]
    fn nothing_is_guessed_among_several() {
        let both = [process(1), process(2)];
        assert_eq!(finder(&[]).find(&both, FIND_LIMIT), Found::Unclear);
        assert_eq!(
            finder(&[process(3)]).find(&[process(1), process(2), process(3)], NOW),
            Found::Unclear
        );
    }

    #[test]
    fn a_process_stays_the_hosts_while_it_exists() {
        let mut finder = finder(&[]);
        finder.find(&[process(1)], NOW);
        assert_eq!(
            finder.find(&[process(2), process(1)], NOW),
            Found::Process(process(1))
        );
        // The system may give the id of an ended process out again.
        let other = PlayerProcess {
            pid: 5,
            ..process(1)
        };
        assert_eq!(finder.find(&[process(2), other], NOW), Found::Unclear);
    }

    #[test]
    fn another_process_takes_over_only_once_the_known_one_stays_away() {
        let mut finder = finder(&[]);
        finder.find(&[process(1)], NOW);
        assert_eq!(finder.find(&[process(2)], NOW), Found::None);
        assert_eq!(
            finder.find(&[process(2)], RETURN_LIMIT),
            Found::Process(process(2))
        );
    }

    #[test]
    fn only_zeros_for_a_while_are_silence_until_sound_comes() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut sound = Sound::default();
        let waiting = HostedCaptureState::Waiting;
        assert_eq!(sound.state(false, true, at(0), &waiting), waiting);
        assert_eq!(sound.state(false, true, at(4), &waiting), waiting);
        let silent = sound.state(false, true, at(5), &waiting);
        assert_eq!(silent, HostedCaptureState::Silent);
        let capturing = sound.state(true, true, at(6), &silent);
        assert_eq!(capturing, HostedCaptureState::Capturing);
        // A short rest in the music is none, and counts from its own start.
        assert_eq!(sound.state(false, true, at(7), &capturing), capturing);
        assert_eq!(sound.state(false, true, at(11), &capturing), capturing);
        assert_eq!(sound.state(false, true, at(12), &capturing), silent);
    }

    #[test]
    fn zeros_at_volume_zero_tell_nothing() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut sound = Sound::default();
        let waiting = HostedCaptureState::Waiting;
        for seconds in [0, 10, 20] {
            assert_eq!(sound.state(false, false, at(seconds), &waiting), waiting);
        }
        assert_eq!(sound.state(false, true, at(21), &waiting), waiting);
        assert_eq!(
            sound.state(false, true, at(26), &waiting),
            HostedCaptureState::Silent
        );
    }

    fn worker(platform: &FakePlatform) -> Worker {
        Worker {
            platform: Arc::new(platform.clone()),
            asking: None,
            report: Arc::new(|_| {}),
            gate: Arc::default(),
            pcm_tap: PcmTap::new(),
            fft: RealTimeFFT::new().feed(),
            finder: Finder::default(),
            demand: CAPTURE,
            since: None,
            running: None,
            failed: None,
            sound: Sound::default(),
            state: HostedCaptureState::Waiting,
            problem_told: false,
        }
    }

    #[test]
    fn a_process_that_never_comes_is_a_problem_until_it_does() {
        let platform = FakePlatform::default();
        let mut worker = worker(&platform);
        let now = Instant::now();
        assert_eq!(worker.capture(true, 1, now), HostedCaptureState::Waiting);
        assert_eq!(
            worker.capture(true, 1, now + FIND_LIMIT),
            HostedCaptureState::Unavailable(CaptureProblem::NoProcess)
        );
        platform.play(&[process(1)]);
        assert_eq!(
            worker.capture(true, 1, now + FIND_LIMIT),
            HostedCaptureState::Waiting
        );
        assert_eq!(lock(&platform.0).started, [process(1)]);
    }

    #[test]
    fn unclear_processes_are_not_captured() {
        let platform = FakePlatform::default();
        platform.play(&[process(1), process(2)]);
        assert_eq!(
            worker(&platform).capture(true, 1, Instant::now()),
            HostedCaptureState::Unavailable(CaptureProblem::UnclearProcess)
        );
        assert!(lock(&platform.0).started.is_empty());
    }

    #[test]
    fn a_refused_capture_is_not_tried_again_for_the_same_process() {
        let platform = FakePlatform::default();
        platform.play(&[process(1)]);
        lock(&platform.0).refusal = Some("refused".to_owned());
        let mut worker = worker(&platform);
        let now = Instant::now();
        let refused = HostedCaptureState::Unavailable(CaptureProblem::Failed("refused".to_owned()));
        assert_eq!(worker.capture(true, 1, now), refused);
        assert_eq!(worker.capture(true, 1, now), refused);
        assert_eq!(lock(&platform.0).started, [process(1)]);

        // The next one, and the same one once the host plays anew.
        platform.play(&[process(2)]);
        assert_eq!(worker.capture(true, 1, now + RETURN_LIMIT), refused);
        worker.follow(Demand::Idle);
        worker.follow(CAPTURE);
        assert_eq!(worker.capture(true, 1, now), refused);
        assert_eq!(
            lock(&platform.0).started,
            [process(1), process(2), process(2)]
        );
    }

    #[test]
    fn a_process_that_ends_gives_way_to_a_new_one() {
        let platform = FakePlatform::default();
        platform.play(&[process(1)]);
        let mut worker = worker(&platform);
        let now = Instant::now();
        worker.capture(true, 1, now);
        platform.play(&[process(2)]);
        // It played for long, but the wait starts when it ends.
        let ended = now + FIND_LIMIT * 2;
        assert_eq!(worker.capture(true, 1, ended), HostedCaptureState::Waiting);
        assert_eq!(lock(&platform.0).started, [process(1)]);
        worker.capture(true, 1, ended + RETURN_LIMIT);
        let system = lock(&platform.0);
        assert_eq!(system.started, [process(1), process(2)]);
        assert_eq!(system.ended, [process(1)]);
    }

    #[test]
    fn another_app_that_played_beside_the_host_never_takes_over() {
        let platform = FakePlatform::default();
        platform.play(&[process(1)]);
        let mut worker = worker(&platform);
        let now = Instant::now();
        worker.capture(true, 1, now);
        platform.play(&[process(1), process(2)]);
        worker.capture(true, 1, now);
        platform.play(&[process(2)]);
        worker.capture(true, 1, now);
        assert_eq!(
            worker.capture(true, 1, now + FIND_LIMIT),
            HostedCaptureState::Unavailable(CaptureProblem::NoProcess)
        );
        platform.play(&[process(1), process(2)]);
        worker.capture(true, 1, now + FIND_LIMIT);
        assert_eq!(lock(&platform.0).started, [process(1), process(1)]);
    }

    #[test]
    fn another_app_that_paused_while_the_host_played_never_takes_over() {
        let platform = FakePlatform::default();
        platform.play(&[process(1)]);
        let mut worker = worker(&platform);
        let now = Instant::now();
        for playing in [
            &[process(1)][..],
            &[process(1), process(2)],
            &[process(1)],
            &[process(2)],
        ] {
            platform.play(playing);
            worker.capture(true, 1, now);
        }
        assert_eq!(
            worker.capture(true, 1, now + FIND_LIMIT),
            HostedCaptureState::Unavailable(CaptureProblem::NoProcess)
        );
        // Nor once the host starts anew while the other app is quiet.
        platform.play(&[]);
        worker.note_before(Instant::now());
        platform.play(&[process(2)]);
        assert_eq!(
            worker.capture(true, 1, now + FIND_LIMIT),
            HostedCaptureState::Unavailable(CaptureProblem::NoProcess)
        );
        assert_eq!(lock(&platform.0).started, [process(1)]);
    }

    #[test]
    fn another_app_that_plays_when_the_capture_resumes_never_takes_over() {
        let platform = FakePlatform::default();
        platform.play(&[process(1)]);
        let mut worker = worker(&platform);
        let now = Instant::now();
        worker.capture(true, 1, now);
        worker.follow(Demand::Idle);
        worker.follow(CAPTURE);
        platform.play(&[process(1), process(2)]);
        worker.capture(true, 1, now);
        platform.play(&[process(2)]);
        worker.capture(true, 1, now);
        assert_eq!(
            worker.capture(true, 1, now + FIND_LIMIT),
            HostedCaptureState::Unavailable(CaptureProblem::NoProcess)
        );
        assert_eq!(lock(&platform.0).started, [process(1), process(1)]);
    }

    #[test]
    fn a_late_note_of_what_plays_is_dropped() {
        let platform = FakePlatform::default();
        platform.play(&[process(1)]);
        let mut worker = worker(&platform);
        worker.note_before(Instant::now());
        assert_eq!(worker.finder.before, [process(1)]);
        platform.play(&[process(2)]);
        worker.note_before(Instant::now() - NOTE_LIMIT * 2);
        assert_eq!(worker.finder.before, [process(1)]);
    }

    /// The player's side with its thread, and everything around it.
    struct Setup {
        platform: FakePlatform,
        states: Receiver<HostedCaptureState>,
        pcm_tap: Arc<PcmTap>,
        fft: RealTimeFFT,
        capture: HostedCapture,
    }

    fn setup() -> Setup {
        let platform = FakePlatform::default();
        let (report, states) = mpsc::channel();
        let pcm_tap = PcmTap::new();
        pcm_tap.set_enabled(true);
        let capture = HostedCapture::new(
            Some(Box::new(platform.clone())),
            Arc::clone(&pcm_tap),
            Arc::new(move |state| report.send(state).unwrap()),
        );
        Setup {
            platform,
            states,
            pcm_tap,
            fft: RealTimeFFT::new(),
            capture,
        }
    }

    impl Setup {
        fn switch(&mut self, host: Option<&str>) {
            self.capture
                .set_host(host.map(str::to_owned), || self.fft.feed());
        }

        fn state(&self) -> HostedCaptureState {
            self.states.recv_timeout(Duration::from_secs(10)).unwrap()
        }
    }

    fn sound(key: &str) -> Option<HostedSound<'_>> {
        Some(HostedSound {
            host: "host",
            key,
            index: 0,
            revision: 1,
            start: 1,
        })
    }

    #[test]
    fn it_captures_only_while_switched_on_wanted_and_playing() {
        let mut s = setup();
        s.platform.play(&[process(1)]);
        s.capture.update(sound("a"), true, 1.0);
        assert!(s.capture.thread.is_none(), "it is off until switched on");

        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        let elsewhere = HostedSound {
            host: "other",
            ..sound("a").unwrap()
        };
        s.capture.update(Some(elsewhere), true, 1.0);
        s.capture.update(sound("a"), false, 1.0);
        s.capture.update(None, true, 1.0);
        assert_eq!(s.capture.demand, Demand::Idle);

        // It ends once the host stops, and once nothing wants the sound.
        for (count, end) in [(1, (None, true)), (2, (sound("a"), false))] {
            s.capture.update(sound("a"), true, 1.0);
            s.platform
                .wait_until(|system| system.started.len() == count);
            s.platform.write(&[0.5; 4]);
            assert_eq!(s.state(), HostedCaptureState::Capturing);
            let (sound, wanted) = end;
            s.capture.update(sound, wanted, 1.0);
            s.platform.wait_until(|system| system.ended.len() == count);
            assert_eq!(s.state(), HostedCaptureState::Waiting);
        }

        s.switch(None);
        assert_eq!(s.state(), HostedCaptureState::Off);
        s.capture.update(sound("a"), true, 1.0);
        assert_eq!(s.capture.demand, Demand::Off);
    }

    #[test]
    fn a_start_that_waits_for_the_user_holds_up_nothing() {
        let mut s = setup();
        let (answer, waiting) = mpsc::channel();
        lock(&s.platform.0).answer = Some(waiting);
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        s.capture.update(sound("a"), true, 1.0);
        s.platform.wait_until(|system| system.started.len() == 1);
        // The thread waits until the answer below, so these return only if they do not.
        s.capture.update(sound("b"), true, 0.0);
        s.capture.close();
        s.switch(None);
        answer.send(()).unwrap();
        s.platform.wait_until(|system| system.ended.len() == 1);
        s.platform.write(&[0.5; 4]);
        assert_eq!(s.pcm_tap.take_consumer().unwrap().slots(), 0);
    }

    #[test]
    fn a_start_from_before_it_was_switched_off_does_not_go_on() {
        let mut s = setup();
        let (answer, waiting) = mpsc::channel();
        lock(&s.platform.0).answer = Some(waiting);
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        s.capture.update(sound("a"), true, 1.0);
        s.platform.wait_until(|system| system.started.len() == 1);
        s.switch(None);
        s.switch(Some("host"));
        s.capture.update(sound("b"), true, 1.0);
        answer.send(()).unwrap();
        s.platform
            .wait_until(|system| system.started.len() == 2 && system.ended.len() == 1);
    }

    #[test]
    fn a_capture_that_still_ends_does_not_reach_the_next_one() {
        let mut s = setup();
        let consumer = s.pcm_tap.take_consumer().unwrap();
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        s.capture.update(sound("a"), true, 1.0);
        s.platform.wait_until(|system| system.sink.is_some());
        let mut old = lock(&s.platform.0).sink.take().unwrap();

        let (answer, waiting) = mpsc::channel();
        lock(&s.platform.0).answer = Some(waiting);
        s.capture.close();
        s.capture.update(sound("b"), true, 1.0);
        old.write(&[0.5; 4]);
        assert_eq!(consumer.slots(), 0);
        assert!(!lock(&s.capture.gate).sounded);

        answer.send(()).unwrap();
        s.platform.wait_until(|system| system.sink.is_some());
        s.platform.write(&[0.5; 4]);
        assert_eq!(consumer.slots(), 4);
    }

    #[test]
    fn a_refusal_that_comes_late_is_not_the_next_tracks() {
        let mut s = setup();
        let (first, waiting) = mpsc::channel();
        {
            let mut system = lock(&s.platform.0);
            system.answer = Some(waiting);
            system.refusal = Some("refused".to_owned());
        }
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        s.capture.update(sound("a"), true, 1.0);
        s.platform.wait_until(|system| system.started.len() == 1);
        let (second, waiting) = mpsc::channel();
        lock(&s.platform.0).answer = Some(waiting);
        s.capture.update(sound("b"), true, 1.0);
        first.send(()).unwrap();
        s.platform.wait_until(|system| system.started.len() == 2);
        assert!(
            s.states
                .try_iter()
                .all(|state| state == HostedCaptureState::Waiting)
        );
        second.send(()).unwrap();
        assert_eq!(
            s.state(),
            HostedCaptureState::Unavailable(CaptureProblem::Failed("refused".to_owned()))
        );
    }

    #[test]
    fn the_next_track_is_a_new_try_without_a_pause_in_between() {
        let mut s = setup();
        let refused = HostedCaptureState::Unavailable(CaptureProblem::Failed("refused".to_owned()));
        lock(&s.platform.0).refusal = Some("refused".to_owned());
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        s.capture.update(sound("a"), true, 1.0);
        assert_eq!(s.state(), refused);
        s.capture.update(sound("b"), true, 1.0);
        assert_eq!(s.state(), HostedCaptureState::TryingAgain);
        assert_eq!(s.state(), refused);
        lock(&s.platform.0).refusal = None;
        s.capture.update(sound("c"), true, 1.0);
        assert_eq!(s.state(), HostedCaptureState::TryingAgain);
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        assert_eq!(lock(&s.platform.0).started, [process(1); 3]);
    }

    #[test]
    fn a_track_that_failed_is_a_new_try_when_it_plays_anew_after_a_pause() {
        let mut s = setup();
        let refused = HostedCaptureState::Unavailable(CaptureProblem::Failed("refused".to_owned()));
        lock(&s.platform.0).refusal = Some("refused".to_owned());
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        s.capture.update(sound("a"), true, 1.0);
        assert_eq!(s.state(), refused);
        s.capture.close();
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        lock(&s.platform.0).refusal = None;
        let anew = sound("a").map(|sound| HostedSound { start: 2, ..sound });
        s.capture.update(anew, true, 1.0);
        assert_eq!(s.state(), HostedCaptureState::TryingAgain);
        assert_eq!(s.state(), HostedCaptureState::Waiting);
    }

    #[test]
    fn the_permission_is_asked_for_before_anything_plays() {
        let mut s = setup();
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        assert_eq!(lock(&s.platform.0).asked, 0, "only when the user is there");

        // The player goes on while the question is open, and the track is captured after it.
        let (answer, question) = mpsc::channel();
        lock(&s.platform.0).answer = Some(question);
        s.capture.ask_permission();
        s.platform.wait_until(|system| system.asked == 1);
        s.platform.play(&[process(1)]);
        s.capture.update(sound("a"), true, 1.0);
        // Turned off and on again, it is still the same question.
        s.switch(None);
        assert_eq!(s.state(), HostedCaptureState::Off);
        s.switch(Some("host"));
        s.capture.ask_permission();
        s.capture.update(sound("a"), true, 1.0);
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        thread::sleep(POLL * 2);
        assert!(lock(&s.platform.0).started.is_empty());
        answer.send(()).unwrap();
        s.platform.wait_until(|system| system.sink.is_some());
        assert_eq!(lock(&s.platform.0).asked, 1);
    }

    #[test]
    fn another_app_that_played_before_is_known_although_the_question_is_open() {
        let mut s = setup();
        s.platform.play(&[process(7)]);
        let (answer, question) = mpsc::channel();
        lock(&s.platform.0).answer = Some(question);
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        s.capture.ask_permission();
        s.platform.wait_until(|system| system.asked == 1);
        s.capture.host_starts("host");
        thread::sleep(NOTE_LIMIT * 2);
        s.capture.update(sound("a"), true, 1.0);
        answer.send(()).unwrap();
        assert_eq!(
            s.state(),
            HostedCaptureState::Unavailable(CaptureProblem::NoProcess)
        );
        assert!(lock(&s.platform.0).started.is_empty());
    }

    #[test]
    fn the_permission_is_asked_for_when_it_is_unclear_which_process_to_capture() {
        let mut s = setup();
        s.platform.play(&[process(1), process(2)]);
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        s.capture.update(sound("a"), true, 1.0);
        s.capture.ask_permission();
        s.platform.wait_until(|system| system.asked == 1);
        assert_eq!(
            s.state(),
            HostedCaptureState::Unavailable(CaptureProblem::UnclearProcess)
        );
        assert!(lock(&s.platform.0).started.is_empty());
    }

    #[test]
    fn a_capture_that_is_switched_off_asks_for_nothing() {
        let mut s = setup();
        s.capture.ask_permission();
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        s.switch(None);
        s.capture.ask_permission();
        assert_eq!(s.state(), HostedCaptureState::Off);
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        assert_eq!(lock(&s.platform.0).asked, 0);
    }

    #[test]
    fn a_problem_that_comes_again_is_told_again() {
        let mut s = setup();
        let refused = HostedCaptureState::Unavailable(CaptureProblem::Failed("refused".to_owned()));
        lock(&s.platform.0).refusal = Some("refused".to_owned());
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        s.capture.update(sound("a"), true, 1.0);
        assert_eq!(s.state(), refused);
        // So fast that the thread mostly finds the end and the new start together.
        for _ in 0..50 {
            s.capture.close();
            s.capture.update(sound("a"), true, 1.0);
            assert_eq!(s.state(), HostedCaptureState::Waiting);
            assert_eq!(s.state(), refused);
        }
    }

    #[test]
    fn nothing_arrives_once_it_is_closed() {
        let mut s = setup();
        let mut consumer = s.pcm_tap.take_consumer().unwrap();
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        s.capture.update(sound("a"), true, 1.0);
        s.platform.wait_until(|system| system.sink.is_some());
        s.platform.write(&[0.5; 4]);
        assert_eq!(consumer.slots(), 4);
        s.capture.close();
        // The callback may still run, and must not start a source over the player's own.
        s.capture.update(None, true, 1.0);
        s.platform.write(&[0.5; 4]);
        assert_eq!(consumer.slots(), 4);
        while consumer.pop().is_ok() {}
        drop(s.capture);
        s.platform.write(&[0.5; 4]);
        assert_eq!(consumer.slots(), 0);
    }

    #[test]
    fn the_volume_of_the_host_is_undone() {
        let mut s = setup();
        let mut consumer = s.pcm_tap.take_consumer().unwrap();
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        s.capture.update(sound("a"), true, 1.0);
        s.platform.wait_until(|system| system.sink.is_some());
        for (gain, written, heard) in [
            (1.0, 0.5, 0.5),
            (0.5, 0.25, 0.5),
            (0.05, -0.025, -0.5),
            // Below the lowest volume the sound gets quieter.
            (0.01, 0.005, 0.1),
            (0.0, 0.0, 0.0),
            // Sound from before the volume went to 0.
            (0.0, 0.5, 0.5),
            // Sound from before the volume went down.
            (0.1, -0.5, -1.0),
        ] {
            s.capture.update(sound("a"), true, gain);
            s.platform.write(&[written; 2]);
            for _ in 0..2 {
                let sample = consumer.pop().unwrap();
                assert!((sample - heard).abs() < 1e-6, "{sample} at volume {gain}");
            }
        }
    }

    #[test]
    fn each_track_starts_anew_in_the_ring() {
        let mut s = setup();
        let (mut consumer, marks) = s.pcm_tap.take_consumer_with_marks().unwrap();
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        s.capture.update(sound("a"), true, 1.0);
        s.platform.wait_until(|system| system.sink.is_some());
        s.platform.write(&[0.5; 4]);
        s.capture.update(sound("a"), true, 1.0);
        s.platform.write(&[0.5; 4]);
        s.capture.update(sound("b"), true, 1.0);
        s.platform.write(&[0.5; 4]);

        let mut taken = 0;
        while consumer.pop().is_ok() {
            taken += 1;
        }
        let mut starts = Vec::new();
        marks.consume(taken, &mut starts);
        let places: Vec<usize> = starts.iter().map(|&(at, _)| at).collect();
        assert_eq!((taken, places), (12, vec![0, 8]));
        assert_eq!(lock(&s.platform.0).started.len(), 1);
    }

    #[test]
    fn it_notes_what_plays_before_the_host_starts_but_not_right_after_it_played() {
        let mut s = setup();
        s.platform.play(&[process(1)]);
        s.switch(Some("host"));
        assert_eq!(s.state(), HostedCaptureState::Waiting);
        let (sender, messages) = mpsc::channel();
        s.capture.thread = Some(sender);
        s.capture.host_starts("other");
        assert!(messages.try_recv().is_err());
        s.capture.host_starts("host");
        assert!(matches!(messages.try_recv(), Ok(Message::Starting(_))));
        s.capture.last_played = Some(Instant::now());
        s.capture.host_starts("host");
        assert!(messages.try_recv().is_err());
    }

    #[test]
    fn a_system_that_cannot_capture_stays_off() {
        let mut capture = HostedCapture::new(None, PcmTap::new(), Arc::new(|_| panic!()));
        let fft = RealTimeFFT::new();
        capture.set_host(Some("host".to_owned()), || fft.feed());
        capture.update(sound("a"), true, 1.0);
        assert!(capture.thread.is_none() && capture.host.is_none());
    }
}
