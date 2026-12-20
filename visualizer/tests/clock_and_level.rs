//! The tempo glide, the clock ease and the level of the signal layer, through the signals of a
//! frame (`Signals::step`). The behaviour is also tested next to its code (`scene/signals.rs`).

use visualizer::frame_probe::{MusicValues, Rhythm, SignalInput, Signals};

/// One frame of the signals without a chart and with no beat to trust (or with one, `trusted`).
fn frame(
    signals: &mut Signals,
    raw: MusicValues,
    trusted: bool,
    song_time: f64,
    wall_dt: f64,
) -> MusicValues {
    let rhythm = Rhythm::default();
    let mut m = raw;
    signals.tick(
        &SignalInput {
            trusted,
            chart: None,
            rhythm: &rhythm,
            song_time,
            wall_dt,
        },
        &mut m,
    );
    m
}

/// The tempo glide through the signals: a step of the target of 3 % is told at once at 60, 120 and
/// 240 bpm (a fixed step of 2 bpm would glide it at 120 and 240), one of 10 % glides and ends
/// exactly on the target (a fixed 0.5 bpm would not at every tempo).
#[test]
fn the_tempo_glide_follows_a_share_of_the_tempo_at_any_tempo() {
    for base in [60.0f32, 120.0, 240.0] {
        let mut signals = Signals::default();
        let at = |bpm: f32| MusicValues {
            bpm,
            ..Default::default()
        };
        let mut t = 0.0;
        let mut step = |signals: &mut Signals, bpm: f32| {
            t += 0.05;
            frame(signals, at(bpm), true, t, 0.05)
        };
        assert_eq!(step(&mut signals, base).tempo, base);
        assert_eq!(step(&mut signals, base * 1.03).tempo, base * 1.03, "{base}");
        let target = base * 1.03 * 1.10;
        let first = step(&mut signals, target).tempo;
        assert!(first > base * 1.03 && first < target, "{base}: {first}");
        for _ in 0..200 {
            step(&mut signals, target);
        }
        assert_eq!(step(&mut signals, target).tempo, target, "{base}");
    }
}

/// The clock between two beats at 20, 30, 60 and 120 frames a second, with the arrival of the
/// frames jittering by a third of a frame, a hit in the middle of an ease, a pause (the song time
/// stands still while the wall time goes on) and a seek: it never goes back, is always a number,
/// never passes the whole beat it eases to, and ends on it exactly, with no arrival distance.
#[test]
fn the_clock_eases_to_each_beat_and_ends_on_it_at_every_frame_rate() {
    for fps in [20.0f64, 30.0, 60.0, 120.0] {
        let mut replay = Replay {
            signals: Signals::default(),
            seed: 7,
            wall: 0.0,
            song: 0.0,
            last: 0.0,
            hits_total: 0,
            fps,
        };
        replay.run(1.0, &[0.1, 0.15, 0.6], false);
        // 0.15 s after the second hit and the third one at 0.6: both eases are over, on the beat.
        assert_eq!(replay.last, 3.0, "{fps}");
        replay.run(2.0, &[0.5], true);
        assert_eq!(replay.last, 4.0, "{fps}: a pause");
        replay.song += 1000.0;
        replay.run(1.0, &[0.2], false);
        assert_eq!(replay.last, 5.0, "{fps}: a seek");
    }
}

struct Replay {
    signals: Signals,
    seed: u32,
    wall: f64,
    song: f64,
    last: f32,
    hits_total: u32,
    fps: f64,
}

impl Replay {
    /// `seconds` of frames, a hit at each of `hits_at` (seconds from now); the song time stands
    /// still while `paused`.
    fn run(&mut self, seconds: f64, hits_at: &[f64], paused: bool) {
        let fps = self.fps;
        let start = self.wall;
        let end = start + seconds;
        let mut hits_left: Vec<f64> = hits_at.iter().map(|h| start + h).collect();
        while self.wall < end {
            self.seed = self
                .seed
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            let jitter = (f64::from(self.seed >> 8) / f64::from(1u32 << 24) - 0.5) * (2.0 / 3.0);
            let dt = (1.0 + jitter) / fps;
            self.wall += dt;
            if !paused {
                self.song += dt;
            }
            let wall = self.wall;
            let fired = hits_left.iter().filter(|&&h| h <= wall).count();
            hits_left.retain(|&h| h > wall);
            self.hits_total += fired as u32;
            let raw = MusicValues {
                hits: fired as u32,
                ..Default::default()
            };
            let m = frame(&mut self.signals, raw, false, self.song, dt);
            assert!(m.clock.is_finite(), "{fps}: {}", m.clock);
            assert!(
                m.clock >= self.last,
                "{fps}: {} after {}",
                m.clock,
                self.last
            );
            assert!(
                m.clock <= self.hits_total as f32,
                "{fps}: {} past {}",
                m.clock,
                self.hits_total
            );
            self.last = m.clock;
        }
    }
}

/// The rank of the slow energy without a chart is the share of the music heard below it: a pause
/// (the wall time goes on, the song time does not) adds nothing to the history, and a loud passage
/// after a quiet history ranks above that history (the old 16-bin `LEVEL_BINS` histogram took the
/// wall seconds of a pause as heard).
#[test]
fn the_level_ranks_the_music_heard_and_a_pause_adds_none_of_it() {
    let run = |paused_seconds: f64| {
        let mut signals = Signals::default();
        let quiet = MusicValues {
            loudness: 0.2,
            ..Default::default()
        };
        let mut m = quiet;
        let mut song = 0.0;
        for _ in 0..1200 {
            song += 0.05;
            m = frame(&mut signals, quiet, false, song, 0.05);
        }
        for _ in 0..(paused_seconds / 0.05) as usize {
            m = frame(&mut signals, quiet, false, song, 0.05);
        }
        m.level
    };
    assert!(
        (run(0.0) - run(100.0)).abs() < 1e-6,
        "{} {}",
        run(0.0),
        run(100.0)
    );
    // A loud passage after a quiet history.
    let mut signals = Signals::default();
    let mut song = 0.0;
    let mut level = 0.0;
    for energy in [0.2f32, 0.9] {
        let raw = MusicValues {
            loudness: energy,
            ..Default::default()
        };
        for _ in 0..1200 {
            song += 0.05;
            level = frame(&mut signals, raw, false, song, 0.05).level;
        }
    }
    assert!(level > run(0.0), "{level} against {}", run(0.0));
}
