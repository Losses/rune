//! The player's live path, one drawn frame at a time, for the tools that replay it offline
//! (such as a replay of recorded tracks).
//!
//! What the player does with the PCM of each frame it draws (`lib.rs`, in the order it does it):
//!
//! 1. it drains everything the audio callback has queued since the last frame, which is one
//!    frame's worth of samples, or more after a stall (a backlog), or none;
//! 2. all of it goes to [`BeatTracker::push`] (`lib.rs:1397-1398`);
//! 3. [`keep_recent`] cuts it to the last quarter second, and when that is not empty it goes to
//!    the scene's audio analysis (`lib.rs:1512-1514`, `Engine::push_pcm`): an empty frame skips it;
//! 4. the tracker's rhythm is masked by [`trusted_rhythm`] (`lib.rs:1531-1534`): with no chart
//!    there is no tempo, beat or confidence (the tracker has none, `rhythm.rs`), and with a chart
//!    those are the chart's;
//! 5. the scene's step reads the levels of the audio analysis for the frame's `dt` and makes the
//!    music values (`Scene::step`, `inputs::music`), among them the hits and the notes.
//!
//! [`LiveReplay`] does the same five things on samples it is given and a frame time it is told,
//! with the production functions themselves (`keep_recent`, `trusted_rhythm`, `Analyzer`, `music`),
//! so that what it reports is what a scene would have been given. It has no clock: the frame's
//! `dt` is passed in, which is what makes a replay the same each time.

use std::time::{Duration, Instant};

use super::audio::Analyzer;
use super::inputs::{EventCounter, MusicValues, WallClock, music};
use crate::chart::{ChartState, trusted_rhythm};
use crate::rhythm::{BeatTracker, Rhythm};

/// What one replayed frame gave.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveFrame {
    /// The tracker's own rhythm after all of the frame's samples (`BeatTracker::rhythm`).
    pub raw: Rhythm,
    /// The rhythm the scene is given: `raw` after [`trusted_rhythm`].
    pub rhythm: Rhythm,
    /// The music values of the frame: `hits`, `notes`, `energy`, the bands and the rest.
    pub music: MusicValues,
}

/// The player's live path over samples given frame by frame (see the module's doc).
pub struct LiveReplay {
    tracker: BeatTracker,
    analyzer: Analyzer,
    heard: EventCounter,
    wall: WallClock,
    channels: usize,
    rate: u32,
    /// The scratch the frame's samples are cut in, as the player's `pcm` buffer is.
    pcm: Vec<f32>,
    /// A fixed instant and the seconds since it, for the wall clock the player reads from the OS.
    origin: Instant,
    elapsed: f64,
    first: bool,
}

impl LiveReplay {
    /// A replay of samples of `channels` interleaved channels at `rate` Hz.
    pub fn new(rate: u32, channels: usize) -> Self {
        Self {
            tracker: BeatTracker::new(rate),
            analyzer: Analyzer::new(rate),
            heard: EventCounter::default(),
            wall: WallClock::default(),
            channels: channels.max(1),
            rate,
            pcm: Vec::new(),
            origin: Instant::now(),
            elapsed: 0.0,
            first: true,
        }
    }

    /// The next frame: `pcm` is all the samples queued since the last frame (interleaved, possibly
    /// none, possibly more than a quarter second), `dt` the seconds the frame took on the wall,
    /// `chart` the chart state the scene has (none for a song with no chart). `song` is the song
    /// time the music values are made at.
    pub fn frame(
        &mut self,
        pcm: &[f32],
        dt: f64,
        chart: Option<&ChartState>,
        song: (f64, bool),
    ) -> LiveFrame {
        self.pcm.clear();
        self.pcm.extend_from_slice(pcm);
        // `lib.rs:1397-1398`: the tracker hears everything, even an empty frame (a no-op).
        self.tracker.push(&self.pcm, self.channels);
        // `keep_recent`, then `lib.rs:1512-1514`: the scene's audio hears the last quarter second,
        // and nothing from an empty frame.
        crate::keep_recent(&mut self.pcm, self.channels, self.rate);
        if !self.pcm.is_empty() {
            self.analyzer.push(&self.pcm, self.channels);
        }
        // `lib.rs:1531-1534`.
        let raw = self.tracker.rhythm();
        let rhythm = trusted_rhythm(raw, chart);
        // `Scene::step`: the analysis steps by the frame's time (a first frame is 1/60 s, a long
        // one is cut to 0.1 s), the music's signals by the wall clock.
        let step = if self.first {
            1.0 / 60.0
        } else {
            dt.clamp(0.0, 0.1)
        };
        self.first = false;
        let levels = self.analyzer.update(step as f32);
        self.elapsed += dt.max(0.0);
        let now = self.origin + Duration::from_secs_f64(self.elapsed);
        let wall = self.wall.tick(now);
        let music = music(&rhythm, chart, levels, song, &mut self.heard, wall);
        LiveFrame { raw, rhythm, music }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;

    /// A steady 4/4 click track at 120 bpm with a low and a high band in it, `seconds` long,
    /// at `rate` Hz, one channel.
    fn clicks(rate: u32, seconds: f64) -> Vec<f32> {
        let n = (seconds * f64::from(rate)) as usize;
        let mut state = 99u32;
        (0..n)
            .map(|i| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                let t = i as f64 / f64::from(rate);
                let in_beat = t % 0.5;
                let kick = if in_beat < 0.05 {
                    (TAU * 60.0 * t).sin() as f32 * (1.0 - in_beat as f32 * 20.0)
                } else {
                    0.0
                };
                let hat = if (t % 0.25) < 0.01 { noise * 0.4 } else { 0.0 };
                0.6 * kick + hat + 0.01 * noise
            })
            .collect()
    }

    fn rhythm_bits(r: &Rhythm) -> [u64; 7] {
        [
            r.bpm.to_bits(),
            r.beat.to_bits(),
            r.confidence.to_bits(),
            r.kick.to_bits(),
            r.snare.to_bits(),
            r.hat.to_bits(),
            r.energy.to_bits(),
        ]
    }

    /// The player's frames of `x`: `per_frame` samples each (one channel).
    fn frames(x: &[f32], per_frame: usize) -> Vec<&[f32]> {
        x.chunks(per_frame).collect()
    }

    #[test]
    fn live_eval_reproduces_the_trackers_onsets_and_energy() {
        // The tracker's own sequence, frame by frame, is the replay's raw one, bit for bit, at
        // the rates and cadences of the player.
        for rate in [44_100u32, 48_000] {
            let x = clicks(rate, 12.0);
            for fps in [20u32, 30, 60] {
                let per = (rate / fps) as usize;
                let mut tracker = BeatTracker::new(rate);
                let mut replay = LiveReplay::new(rate, 1);
                let mut seen_onset = false;
                for f in frames(&x, per) {
                    tracker.push(f, 1);
                    let alone = tracker.rhythm();
                    let got = replay.frame(f, 1.0 / f64::from(fps), None, (0.0, true));
                    assert_eq!(
                        rhythm_bits(&got.raw),
                        rhythm_bits(&alone),
                        "{rate} Hz, {fps} fps"
                    );
                    seen_onset |= got.raw.kick > 0.5;
                }
                assert!(seen_onset, "the click track has kicks for the tracker");
            }
        }
    }

    #[test]
    fn a_backlog_and_an_empty_frame_are_heard_as_the_player_hears_them() {
        let rate = 44_100u32;
        let x = clicks(rate, 8.0);
        // Frames of 1/60 s, with a stall: one frame of 0.6 s (a backlog over a quarter second),
        // then empty frames, as the player drains when the audio callback has not run.
        let per = (rate / 60) as usize;
        let mut plan: Vec<&[f32]> = vec![];
        let mut at = 0;
        let mut step = 0;
        while at < x.len() {
            let take = match step % 90 {
                40 => (rate as f64 * 0.6) as usize,
                41..=43 => 0,
                _ => per,
            }
            .min(x.len() - at);
            plan.push(&x[at..at + take]);
            at += take;
            step += 1;
        }
        let mut tracker = BeatTracker::new(rate);
        let mut analyzer = Analyzer::new(rate);
        let mut replay = LiveReplay::new(rate, 1);
        let (mut backlogs, mut empties) = (0, 0);
        for (i, f) in plan.iter().enumerate() {
            // The tracker hears all of it; the analysis hears the last quarter second, none of an
            // empty frame.
            tracker.push(f, 1);
            let mut recent = f.to_vec();
            crate::keep_recent(&mut recent, 1, rate);
            if !recent.is_empty() {
                analyzer.push(&recent, 1);
            }
            backlogs += usize::from(f.len() > rate as usize / 4);
            empties += usize::from(f.is_empty());
            let dt = 1.0 / 60.0;
            let got = replay.frame(f, dt, None, (i as f64 * dt, true));
            // The scene's audio heard the same samples: its levels are a plain analyzer's, stepped
            // by the same time (a first frame is 1/60 s).
            let levels = analyzer.update(dt as f32);
            assert_eq!(got.music.bass.to_bits(), levels.bass.to_bits(), "frame {i}");
            assert_eq!(got.music.mids.to_bits(), levels.mids.to_bits(), "frame {i}");
            assert_eq!(
                got.music.treble.to_bits(),
                levels.treble.to_bits(),
                "frame {i}"
            );
            assert_eq!(
                rhythm_bits(&got.raw),
                rhythm_bits(&tracker.rhythm()),
                "frame {i}"
            );
            // Without a chart there is no tempo, beat or confidence; the onsets and the energy of
            // the tracker stay.
            let r = got.rhythm;
            assert_eq!((r.bpm, r.beat, r.confidence), (0.0, 0.0, 0.0), "frame {i}");
            assert_eq!(
                (r.kick, r.snare, r.hat, r.energy),
                (got.raw.kick, got.raw.snare, got.raw.hat, got.raw.energy),
                "frame {i}"
            );
            // The music values read the masked rhythm.
            assert_eq!(got.music.bpm, 0.0, "frame {i}");
            assert_eq!(got.music.energy, r.energy as f32, "frame {i}");
        }
        assert!(backlogs >= 2 && empties >= 5, "{backlogs} {empties}");
    }

    #[test]
    fn a_chart_replaces_the_trackers_tempo_and_keeps_its_onsets() {
        let state = ChartState {
            bpm: 120.0,
            beat: 12.5,
            beat_confidence: 0.8,
            ..ChartState::default()
        };
        let rate = 44_100u32;
        let x = clicks(rate, 3.0);
        let mut replay = LiveReplay::new(rate, 1);
        for f in frames(&x, (rate / 60) as usize) {
            let got = replay.frame(f, 1.0 / 60.0, Some(&state), (1.0, true));
            assert_eq!(
                (got.rhythm.bpm, got.rhythm.beat, got.rhythm.confidence),
                (120.0, 12.5, 0.8)
            );
            assert_eq!(got.rhythm.kick.to_bits(), got.raw.kick.to_bits());
        }
    }
}
