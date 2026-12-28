//! Whether the visuals follow the tracks that Apple Music plays on this device, for the setting
//! and for what the visualizer is given.

use std::path::{Path, PathBuf};

use playback::hosted::{CaptureProblem, HostedCaptureState};

use crate::messages::{AppleMusicVisualsChanged, AppleMusicVisualsState};

/// The setting, and what came of it.
#[derive(Default)]
pub(crate) struct HostedVisuals {
    enabled: bool,
    /// Whether this device's player can capture hosted tracks.
    can_capture: bool,
    /// Whether Apple Music last said that it can play here.
    host_ready: bool,
    capture: Capture,
    /// The track of Apple Music that plays, or that played last if nothing did since.
    track: Option<PathBuf>,
    /// Whether any sound came since the setting was turned on.
    heard: bool,
    /// Why the visuals went without the sound of the current track. Capturing depends on
    /// something using the sound, so the visualizer must not come back as soon as it left.
    gave_up: Option<AppleMusicVisualsState>,
}

/// What the player last said of the capture, as far as it matters here.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Capture {
    #[default]
    Waiting,
    Capturing,
}

impl HostedVisuals {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn enable(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.forget();
        }
    }

    pub fn can_capture(&mut self, can_capture: bool) {
        self.can_capture = can_capture;
    }

    pub fn host_ready(&mut self, can_play: bool) {
        self.host_ready = can_play;
    }

    /// Whether `track` is what [`Self::plays`] was last told.
    pub fn knows(&self, track: Option<&Path>) -> bool {
        self.track.as_deref() == track
    }

    /// The track of Apple Music at this path plays, or one from elsewhere. What stood in the way
    /// of the one before may be gone, but not a denied permission, which is what silence from the
    /// start most likely is.
    pub fn plays(&mut self, track: Option<&Path>) {
        if self.knows(track) {
            return;
        }
        self.track = track.map(Path::to_owned);
        self.try_again();
    }

    fn try_again(&mut self) {
        if self.gave_up != Some(AppleMusicVisualsState::NoSound) {
            self.gave_up = None;
        }
    }

    pub fn captured(&mut self, state: &HostedCaptureState) {
        self.capture = Capture::Waiting;
        match state {
            HostedCaptureState::Off => self.forget(),
            HostedCaptureState::Waiting => {}
            HostedCaptureState::TryingAgain => self.try_again(),
            HostedCaptureState::Capturing => {
                self.capture = Capture::Capturing;
                self.heard = true;
                self.gave_up = None;
            }
            // Music that was heard before has a silent passage now.
            HostedCaptureState::Silent if self.heard => self.capture = Capture::Capturing,
            HostedCaptureState::Silent => self.gave_up = Some(AppleMusicVisualsState::NoSound),
            HostedCaptureState::Unavailable(problem) => {
                self.gave_up = Some(match problem {
                    CaptureProblem::NoProcess => AppleMusicVisualsState::PlaysElsewhere,
                    CaptureProblem::UnclearProcess => AppleMusicVisualsState::AnotherAppPlays,
                    CaptureProblem::Failed(_) => AppleMusicVisualsState::Failed,
                });
            }
        }
    }

    fn forget(&mut self) {
        self.capture = Capture::Waiting;
        self.heard = false;
        self.gave_up = None;
    }

    /// Whether the visualizer gets the sound of a track that Apple Music plays.
    pub fn feeds_the_visualizer(&self) -> bool {
        self.enabled && self.can_capture && self.gave_up.is_none()
    }

    /// What the UI is told.
    pub fn report(&self) -> AppleMusicVisualsChanged {
        let state = match (self.enabled && self.can_capture, self.gave_up, self.capture) {
            (false, ..) => AppleMusicVisualsState::Off,
            (true, Some(gave_up), _) => gave_up,
            (true, None, Capture::Waiting) => AppleMusicVisualsState::Waiting,
            (true, None, Capture::Capturing) => AppleMusicVisualsState::Following,
        };
        AppleMusicVisualsChanged {
            available: self.can_capture && self.host_ready,
            state,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> HostedVisuals {
        let mut visuals = HostedVisuals::default();
        visuals.can_capture(true);
        visuals.enable(true);
        visuals
    }

    #[test]
    fn the_setting_is_offered_once_this_device_can_capture_and_apple_music_can_play() {
        let mut visuals = HostedVisuals::default();
        visuals.host_ready(true);
        assert!(!visuals.report().available);
        visuals.can_capture(true);
        assert!(visuals.report().available);
        visuals.host_ready(false);
        assert!(!visuals.report().available);
    }

    #[test]
    fn the_visualizer_is_fed_only_while_the_setting_is_on_and_can_work() {
        let mut visuals = HostedVisuals::default();
        assert!(!visuals.feeds_the_visualizer());
        visuals.enable(true);
        assert!(!visuals.feeds_the_visualizer());
        assert_eq!(visuals.report().state, AppleMusicVisualsState::Off);
        visuals.can_capture(true);
        assert!(visuals.feeds_the_visualizer());
        assert_eq!(visuals.report().state, AppleMusicVisualsState::Waiting);
        visuals.captured(&HostedCaptureState::Capturing);
        assert_eq!(visuals.report().state, AppleMusicVisualsState::Following);
        visuals.enable(false);
        assert!(!visuals.feeds_the_visualizer());
        assert_eq!(visuals.report().state, AppleMusicVisualsState::Off);
    }

    #[test]
    fn a_problem_lasts_until_the_next_track_or_until_sound_comes() {
        for (problem, state) in [
            (
                CaptureProblem::NoProcess,
                AppleMusicVisualsState::PlaysElsewhere,
            ),
            (
                CaptureProblem::UnclearProcess,
                AppleMusicVisualsState::AnotherAppPlays,
            ),
            (
                CaptureProblem::Failed("refused".to_owned()),
                AppleMusicVisualsState::Failed,
            ),
        ] {
            let mut visuals = on();
            visuals.plays(Some(Path::new("hosted://appleMusic/1")));
            visuals.captured(&HostedCaptureState::Unavailable(problem.clone()));
            // The capture waits as soon as the visualizer is gone and nothing else wants it.
            visuals.captured(&HostedCaptureState::Waiting);
            assert!(!visuals.feeds_the_visualizer());
            assert_eq!(visuals.report().state, state);
            // Each report of the player names the track again.
            visuals.plays(Some(Path::new("hosted://appleMusic/1")));
            assert!(!visuals.feeds_the_visualizer());
            visuals.plays(Some(Path::new("hosted://appleMusic/2")));
            assert!(visuals.feeds_the_visualizer());

            // It came late, and belongs to the track before.
            visuals.captured(&HostedCaptureState::Unavailable(problem.clone()));
            visuals.captured(&HostedCaptureState::TryingAgain);
            assert!(visuals.feeds_the_visualizer());

            // The same track again, after one from elsewhere.
            visuals.captured(&HostedCaptureState::Unavailable(problem.clone()));
            visuals.plays(None);
            visuals.plays(Some(Path::new("hosted://appleMusic/2")));
            assert!(visuals.feeds_the_visualizer());
            assert_eq!(visuals.report().state, AppleMusicVisualsState::Waiting);

            visuals.captured(&HostedCaptureState::Unavailable(problem));
            visuals.captured(&HostedCaptureState::Capturing);
            assert!(visuals.feeds_the_visualizer());
        }
    }

    #[test]
    fn silence_counts_only_when_nothing_was_heard_and_lasts_over_tracks() {
        let mut visuals = on();
        visuals.captured(&HostedCaptureState::Silent);
        visuals.captured(&HostedCaptureState::TryingAgain);
        visuals.captured(&HostedCaptureState::Waiting);
        visuals.plays(Some(Path::new("hosted://appleMusic/2")));
        assert!(!visuals.feeds_the_visualizer());
        assert_eq!(visuals.report().state, AppleMusicVisualsState::NoSound);
        // The user allowed it.
        visuals.captured(&HostedCaptureState::Capturing);
        assert!(visuals.feeds_the_visualizer());
        visuals.captured(&HostedCaptureState::Silent);
        assert!(visuals.feeds_the_visualizer());
        assert_eq!(visuals.report().state, AppleMusicVisualsState::Following);
        // Turning it off and on tries again from the start.
        visuals.enable(false);
        visuals.enable(true);
        visuals.captured(&HostedCaptureState::Silent);
        assert_eq!(visuals.report().state, AppleMusicVisualsState::NoSound);
    }
}
