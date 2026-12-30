//! Throttles OS media-control playback updates across platforms.
//!
//! System media controls (Windows SMTC, macOS Now Playing, Linux MPRIS, iOS MPNowPlayingInfoCenter,
//! Android MediaSession) advance the displayed elapsed time on their own at the reported playback
//! rate. Because the player reports progress at 10 Hz, forwarding every report would flood OS IPC
//! buses. [`ShownPlayback`] suppresses redundant reports and only emits when the playback kind
//! changes (`Stopped` / `Paused` / `Playing`), the rate changes, the position jumps past [`JUMP`]
//! (e.g. after a seek or stall), or new metadata arrived.

use std::time::{Duration, Instant};

use crate::MediaPlayback;

/// How far a reported position may be from where the system has moved the elapsed time before it
/// counts as a jump, such as a seek. Reports come ten times a second and the audio keeps close to
/// the wall clock, so only a jump, or playback that stalls, goes past it.
const JUMP: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaybackKind {
    Stopped,
    Paused,
    Playing,
}

/// The playback state the OS media controls currently show: the playback kind, rate, and elapsed
/// time at the moment it was written, from which the system advances it at that rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShownPlayback {
    kind: PlaybackKind,
    rate: f64,
    elapsed: Duration,
    at: Instant,
    // New metadata arrived since a report was last written, so the next one is written whatever
    // it says.
    stale: bool,
}

impl ShownPlayback {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            kind: PlaybackKind::Stopped,
            rate: 0.0,
            elapsed: Duration::ZERO,
            at: now,
            stale: true,
        }
    }

    /// Where the system has moved the elapsed time to by `now`.
    fn elapsed_at(&self, now: Instant) -> Duration {
        self.elapsed + now.saturating_duration_since(self.at).mul_f64(self.rate)
    }

    /// Forces the next report to be written even if its state and position match what is shown.
    #[cfg(target_os = "ios")]
    pub(crate) fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Takes a report of the player's playback at `now`, and returns whether the system needs it.
    /// One that it needs becomes what the system shows. A report without a position, or one of a
    /// stopped player, keeps the elapsed time where the system has it.
    #[cfg(any(test, target_os = "android"))]
    pub(crate) fn report(&mut self, playback: &MediaPlayback, now: Instant) -> bool {
        self.report_with_buffering(playback, false, now)
    }

    /// Same as [`Self::report`], except when `buffering` is `true` during `Playing` the
    /// tracked playback rate is held at `0.0` so elapsed time stays frozen until buffering ends.
    pub(crate) fn report_with_buffering(
        &mut self,
        playback: &MediaPlayback,
        buffering: bool,
        now: Instant,
    ) -> bool {
        let (kind, rate, progress) = match playback {
            MediaPlayback::Playing { progress } => (
                PlaybackKind::Playing,
                if buffering { 0.0 } else { 1.0 },
                progress.map(|p| p.0),
            ),
            MediaPlayback::Paused { progress } => {
                (PlaybackKind::Paused, 0.0, progress.map(|p| p.0))
            }
            MediaPlayback::Stopped => (PlaybackKind::Stopped, 0.0, None),
        };
        let elapsed = progress.unwrap_or_else(|| self.elapsed_at(now));
        let needed = self.stale
            || kind != self.kind
            || rate != self.rate
            || self.elapsed_at(now).abs_diff(elapsed) > JUMP;
        if needed {
            *self = Self {
                kind,
                rate,
                elapsed,
                at: now,
                stale: false,
            };
        }
        needed
    }

    /// A new item starts from its beginning, at the same kind and rate, until the player reports
    /// otherwise.
    pub(crate) fn new_item(&mut self, now: Instant) {
        *self = Self {
            kind: self.kind,
            rate: self.rate,
            elapsed: Duration::ZERO,
            at: now,
            stale: true,
        };
    }

    /// The rate and elapsed time for a write at `now`. The system measures the elapsed time from
    /// the write on, so it is moved on to `now` first.
    #[cfg(any(test, target_os = "ios", target_os = "android"))]
    pub(crate) fn write_at(&mut self, now: Instant) -> (f64, Duration) {
        self.elapsed = self.elapsed_at(now);
        self.at = now;
        (self.rate, self.elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MediaPosition;

    fn playing(seconds: f64) -> MediaPlayback {
        MediaPlayback::Playing {
            progress: Some(MediaPosition(Duration::from_secs_f64(seconds))),
        }
    }

    fn paused(seconds: f64) -> MediaPlayback {
        MediaPlayback::Paused {
            progress: Some(MediaPosition(Duration::from_secs_f64(seconds))),
        }
    }

    fn after(start: Instant, seconds: f64) -> Instant {
        start + Duration::from_secs_f64(seconds)
    }

    #[test]
    fn the_first_report_is_written() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&paused(0.0), start));
        assert!(!shown.report(&paused(0.0), after(start, 0.1)));
    }

    #[test]
    fn reports_that_follow_the_shown_progress_are_not_written() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&playing(10.0), start));
        for tenth in 1..=100 {
            let seconds = f64::from(tenth) / 10.0;
            assert!(
                !shown.report(&playing(10.0 + seconds), after(start, seconds)),
                "{seconds} s"
            );
        }
    }

    #[test]
    fn pause_and_play_are_each_written_once() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&playing(10.0), start));
        assert!(shown.report(&paused(12.0), after(start, 2.0)));
        assert!(!shown.report(&paused(12.0), after(start, 2.1)));
        // A paused track does not move on, however long it waits.
        assert!(!shown.report(&paused(12.0), after(start, 60.0)));
        assert!(shown.report(&playing(12.0), after(start, 61.0)));
        assert!(!shown.report(&playing(12.5), after(start, 61.5)));
    }

    #[test]
    fn paused_and_stopped_transitions_are_never_swallowed() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&paused(10.0), start));
        assert!(shown.report(&MediaPlayback::Stopped, after(start, 1.0)));
        assert!(!shown.report(&MediaPlayback::Stopped, after(start, 1.1)));
        assert!(shown.report(&paused(10.0), after(start, 2.0)));
        assert!(!shown.report(&paused(10.0), after(start, 2.1)));
    }

    #[test]
    fn a_seek_is_written() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&playing(10.0), start));
        assert!(shown.report(&playing(60.0), after(start, 0.1)));
        assert!(!shown.report(&playing(60.1), after(start, 0.2)));
        assert!(shown.report(&playing(5.0), after(start, 0.3)));
        assert!(shown.report(&paused(5.0), after(start, 0.4)));
        assert!(shown.report(&paused(30.0), after(start, 0.5)));
    }

    #[test]
    fn playback_that_stalls_is_written_once_it_is_a_second_behind() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&playing(10.0), start));
        assert!(!shown.report(&playing(10.0), after(start, 0.5)));
        assert!(!shown.report(&playing(10.0), after(start, 1.0)));
        assert!(shown.report(&playing(10.0), after(start, 1.1)));
    }

    #[test]
    fn the_report_after_new_metadata_is_written() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&playing(100.0), start));
        shown.new_item(after(start, 1.0));
        assert_eq!(shown.elapsed_at(after(start, 1.0)), Duration::ZERO);
        assert!(shown.report(&playing(0.05), after(start, 1.05)));
        assert!(!shown.report(&playing(0.15), after(start, 1.15)));
    }

    #[test]
    fn stopped_keeps_the_elapsed_time_where_it_is() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&playing(10.0), start));
        assert!(shown.report(&MediaPlayback::Stopped, after(start, 2.0)));
        assert_eq!(shown.elapsed_at(after(start, 5.0)), Duration::from_secs(12));
        assert!(!shown.report(&MediaPlayback::Stopped, after(start, 6.0)));
    }

    #[test]
    fn a_report_without_a_position_keeps_the_shown_one() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report(&paused(10.0), start));
        let resumed = MediaPlayback::Playing { progress: None };
        assert!(shown.report(&resumed, after(start, 5.0)));
        assert_eq!(shown.elapsed_at(after(start, 7.0)), Duration::from_secs(12));
    }

    #[test]
    fn buffering_freezes_elapsed_time_and_resumes_when_cleared() {
        let start = Instant::now();
        let mut shown = ShownPlayback::new(start);
        assert!(shown.report_with_buffering(&playing(10.0), false, start));
        // Entering buffering emits immediately and freezes rate at 0.0.
        assert!(shown.report_with_buffering(&playing(10.0), true, after(start, 0.2)));
        assert_eq!(
            shown.write_at(after(start, 5.0)),
            (0.0, Duration::from_secs(10))
        );
        // Staying buffered does not emit redundant updates or drift elapsed time.
        assert!(!shown.report_with_buffering(&playing(10.0), true, after(start, 6.0)));
        // Clearing buffering emits immediately and resumes advancing at 1.0x.
        assert!(shown.report_with_buffering(&playing(10.0), false, after(start, 6.5)));
        assert_eq!(
            shown.write_at(after(start, 8.5)),
            (1.0, Duration::from_secs(12))
        );
    }
}
