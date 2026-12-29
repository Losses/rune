//! What the hand hears of the music.

/// Where [`Music::from_signal`] finds each value: the place in the signal and the name that the
/// one who sends the signal has for it.
pub const SIGNAL: [(usize, &str); 20] = [
    (SONG_TIME, "song_time"),
    (PLAYING, "playing"),
    (BEATS_PER_BAR, "beats_per_bar"),
    (BAR, "bar"),
    (NEXT_ENERGY, "next_energy"),
    (LOW, "low"),
    (MID, "mid"),
    (HIGH, "high"),
    (HAS_CHART, "has_chart"),
    (CLOCK, "clock"),
    (METER, "meter"),
    (LOCKED, "locked"),
    (DRIVE, "drive"),
    (INTENSITY, "intensity"),
    (CUES, "cues"),
    (CUE_IN, "cue_in"),
    (NOTES, "notes"),
    (LEVEL, "level"),
    (BEAT_TEMPO, "beat_tempo"),
    (AUDIBLE, "audible"),
];
/// How many values a signal has at least.
pub const SIGNAL_LENGTH: usize = AUDIBLE + 1;

const SONG_TIME: usize = 0;
const PLAYING: usize = 1;
const BEATS_PER_BAR: usize = 5;
const BAR: usize = 6;
const NEXT_ENERGY: usize = 16;
const LOW: usize = 20;
const MID: usize = 21;
const HIGH: usize = 22;
const HAS_CHART: usize = 35;
const CLOCK: usize = 41;
const METER: usize = 42;
const LOCKED: usize = 43;
const DRIVE: usize = 44;
const INTENSITY: usize = 45;
const CUES: usize = 46;
const CUE_IN: usize = 48;
const NOTES: usize = 49;
const LEVEL: usize = 57;
const BEAT_TEMPO: usize = 58;
const AUDIBLE: usize = 61;

/// The music at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Music {
    pub playing: bool,
    /// The time of the song, in seconds.
    pub song_time: f64,
    /// Whether the beats are known. Otherwise the tempo, the clock and the bars say nothing.
    pub steady: bool,
    /// Beats a minute, and a clock that counts the beats.
    pub tempo: f64,
    pub clock: f64,
    /// How many beats a bar has, and how many of them have passed in the bar that is on.
    pub meter: f64,
    pub in_bar: f64,
    /// How lively it is, from 0 to 1.
    pub energy: f32,
    /// How much is heard, from 0 to 1.
    pub audible: f32,
    /// How hard a kick, a snare and a hat hit just now, from 0 to 1. It rings off quickly.
    pub strikes: [f32; 3],
    /// How many notes and big moments there were since the last signal.
    pub notes: u32,
    pub cues: u32,
    /// How lively the next section is and in how many seconds it begins, where that is known.
    pub next: Option<Next>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Next {
    pub energy: f32,
    pub seconds: f64,
}

impl Default for Music {
    fn default() -> Self {
        Self {
            playing: false,
            song_time: 0.0,
            steady: true,
            tempo: 120.0,
            clock: 0.0,
            meter: 4.0,
            in_bar: 0.0,
            energy: 0.0,
            audible: 0.0,
            strikes: [0.0; 3],
            notes: 0,
            cues: 0,
            next: None,
        }
    }
}

impl Music {
    /// What this music has become after `age` seconds.
    pub fn after(mut self, age: f64) -> Self {
        if self.playing && self.steady {
            let beats = age * self.tempo / 60.0;
            self.clock += beats;
            self.in_bar += beats;
        }
        self.next = self.next.map(|next| Next {
            seconds: next.seconds - age,
            ..next
        });
        self
    }

    /// Reads a signal. `None` is for one that is too short or that has no numbers in it.
    pub fn from_signal(signal: &[f32]) -> Option<Self> {
        let signal = signal.get(..SIGNAL_LENGTH)?;
        if SIGNAL.iter().any(|&(at, _)| !signal[at].is_finite()) {
            return None;
        }
        let charted = signal[HAS_CHART] > 0.5;
        let clock = f64::from(signal[CLOCK]);
        let meter = f64::from(signal[METER].max(1.0));
        let in_bar = if charted && signal[BEATS_PER_BAR] >= 1.0 {
            f64::from(signal[BAR]).rem_euclid(1.0) * meter
        } else {
            clock.rem_euclid(meter)
        };
        let moment = (signal[DRIVE] + signal[INTENSITY]) * 0.5;
        let energy = if charted {
            moment * 0.6 + signal[LEVEL] * 0.4
        } else {
            moment
        };
        let seconds = f64::from(signal[CUE_IN]);
        Some(Self {
            playing: signal[PLAYING] > 0.5,
            song_time: f64::from(signal[SONG_TIME]),
            steady: signal[LOCKED] > 0.5,
            tempo: f64::from(signal[BEAT_TEMPO].clamp(40.0, 260.0)),
            clock,
            meter,
            in_bar,
            energy: energy.clamp(0.0, 1.0),
            audible: signal[AUDIBLE].clamp(0.0, 1.0),
            strikes: [signal[LOW], signal[MID], signal[HIGH]],
            notes: signal[NOTES] as u32,
            cues: signal[CUES] as u32,
            next: (charted && seconds >= 0.0).then_some(Next {
                energy: signal[NEXT_ENERGY],
                seconds,
            }),
        })
    }
}
