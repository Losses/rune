//! The signals a scene is meant to read instead of the raw findings: a tempo that is never 0, a
//! beat clock that always runs, how sure the beat is, how much is going on, and the moments that
//! matter (big cues, melody notes, hard impacts). They are made once per frame from the raw
//! values of [`super::inputs::music`], the beat tracker and the chart, so that every scene gets the
//! same answer to "is there a beat" and "is this a big moment" and none has to work it out from
//! `bpm`, `feel` and `energy` again.
//!
//! The moments only fire on a steady frame: the song time moved forward by a frame's worth and
//! the chart is the same as before. A seek, a stall, a new song and the chart arriving fire
//! nothing.

use crate::chart::{ChartState, DRUMLESS_BELOW, LatestOnset, lifts, section_level};
use crate::rhythm::Rhythm;

use super::inputs::{MusicValues, visual_pace_divisor};

/// Time constant (seconds) of `hit` fading after a hit: a swell a scene can ride that is gone
/// within about half a second, slower than a kick's own envelope so that it reads on a screen.
pub const HIT_DECAY: f64 = 0.2;
/// The least time (seconds) between two hits made from onsets: twice that is 4 per second, the
/// most a scene should be asked to move on, whatever the music does.
pub const HIT_GAP: f64 = 0.25;
/// Onsets of the chart weaker than this (strength 0 to about 1, relative to the song) are not
/// hits: ornaments and noise, not moments.
pub const CHART_HIT_MIN: f64 = 0.3;
/// A live onset (kick, snare or hat, 1 on a hit as strong as the recent strongest) must rise
/// above this to be a hit.
pub const LIVE_HIT_MIN: f64 = 0.5;
/// A song time that moves by more than this between frames (seconds) is a seek or a stall, not
/// a frame: no hit comes of it.
pub const HIT_MAX_FRAME: f64 = 2.0;
/// The time constants (seconds) the music's signals fade or follow by with the wall clock: the
/// slowest of them says how long a frame can be before more of it shows nothing more (see
/// [`MAX_WALL_DT`]). A test holds this list to every such constant of the file.
#[allow(dead_code)]
pub fn decays() -> [f64; 13] {
    [
        HIT_DECAY,
        TEMPO_GLIDE,
        LOCK_SMOOTH,
        DRIVE_SMOOTH_CHART,
        DRIVE_SMOOTH_LIVE,
        INTENSITY_SMOOTH,
        CUE_DECAY,
        NOTE_SLOW,
        NOTE_DECAY,
        BAND_ATTACK,
        BAND_RELEASE,
        IMPACT_DECAY,
        CLOCK_STEP,
    ]
}
/// The wall time (seconds) after which every fade of the music's signals is over: the slowest
/// time constant of [`decays`] times `ln 510`, at which it has fallen under half a step of an
/// 8-bit display (1/510), so more time shows nothing. A frame longer than this is the app away:
/// the fades take this much of it, the timers and phases all of it.
pub const MAX_WALL_DT: f64 = 9.36;
/// The streams of the chart, as indices into [`ChartState::latest`], that make hits when there
/// is no beat: the lead (or this one when nothing leads) and the phrase starts.
const FALLBACK_STREAM: usize = 3;
const PHRASE_STREAM: usize = 4;

/// What [`HitCounter::tick`] looks at in one frame.
pub struct HitInput<'a> {
    /// The beats of this frame when they are to be trusted (0 otherwise), and whether they are.
    pub beats: u32,
    pub trusted: bool,
    pub chart: Option<&'a ChartState>,
    pub rhythm: &'a Rhythm,
    /// The song time, and the wall seconds since the last frame.
    pub song_time: f64,
    pub wall_dt: f64,
}

/// Makes the moments to move on from whatever the music has. Tick it once per frame.
///
/// In order of what there is: every trusted beat (strength 1); else, with a chart, its onsets of
/// the leading stream (the harmonic one when none leads) and phrase starts; else the live
/// tracker's onsets. Onsets weaker than a threshold are left out and two are never closer than
/// [`HIT_GAP`]. A seek or a stall, and the chart arriving, fire nothing.
#[derive(Clone, Debug)]
pub struct HitCounter {
    /// The song time of the last frame, if any.
    time: Option<f64>,
    /// Whether the last frame had a chart.
    chart: bool,
    /// Onsets seen of each chart stream so far.
    seen: [usize; 5],
    /// Whether the live onset was above [`LIVE_HIT_MIN`] in the last frame.
    above: bool,
    /// The song time of the last hit made from an onset.
    last_hit: f64,
    /// The song time of the last hit made from a beat: where the song has no drums here, a note
    /// is held back until [`HIT_GAP`] after it.
    last_beat_hit: f64,
    /// Whether the last hit was a note's, made where the song has no drums: a beat is held back
    /// until [`HIT_GAP`] after it, so that a drum entry does not hit twice in a row.
    last_hit_drumless: bool,
    /// The envelope `hit`.
    envelope: f64,
}

impl Default for HitCounter {
    fn default() -> Self {
        Self {
            time: None,
            chart: false,
            seen: [0; 5],
            above: false,
            last_hit: f64::NEG_INFINITY,
            last_beat_hit: f64::NEG_INFINITY,
            last_hit_drumless: false,
            envelope: 0.0,
        }
    }
}

impl HitCounter {
    /// The hits since the last frame and the envelope now.
    pub fn tick(&mut self, input: &HitInput) -> (u32, f32) {
        let has_chart = input.chart.is_some();
        let steady = self.time.is_some_and(|before| {
            (0.0..=HIT_MAX_FRAME).contains(&(input.song_time - before)) && self.chart == has_chart
        });
        self.time = Some(input.song_time);
        self.chart = has_chart;
        if !steady {
            self.last_hit = f64::NEG_INFINITY;
            self.last_beat_hit = f64::NEG_INFINITY;
            self.last_hit_drumless = false;
        }
        self.envelope *= (-f64::min(input.wall_dt.max(0.0), MAX_WALL_DT) / HIT_DECAY).exp();

        // The beats of this frame are hits where the beat is trusted and the song has drums here.
        let beat_hits = input.trusted
            && input
                .chart
                .and_then(|c| c.drum_local)
                .is_none_or(|w| w >= DRUMLESS_BELOW);
        let (hits, strength) = if beat_hits {
            self.seen = input.chart.map_or([0; 5], |c| c.latest.map(|l| l.count));
            self.above = false;
            if self.last_hit_drumless && input.song_time - self.last_hit < HIT_GAP {
                // A note hit just before the drums came in: this beat would be the second hit
                // within the gap.
                (0, 0.0)
            } else {
                if input.beats > 0 {
                    self.last_beat_hit = input.song_time;
                    self.last_hit_drumless = false;
                }
                (input.beats, 1.0)
            }
        } else if let Some(chart) = input.chart {
            self.above = false;
            self.chart_onsets(chart, steady)
        } else {
            self.seen = [0; 5];
            self.live_onset(input.rhythm, input.song_time, steady)
        };
        if hits > 0 {
            self.envelope = strength.clamp(0.0, 1.0);
        }
        (hits, self.envelope as f32)
    }

    /// The number and the greatest strength of the hits made of the new onsets of the streams
    /// that count now.
    fn chart_onsets(&mut self, chart: &ChartState, steady: bool) -> (u32, f64) {
        // The chart counts streams from 1 with 0 for none.
        let lead = match chart.lead as usize {
            0 => FALLBACK_STREAM,
            stream => stream - 1,
        };
        let mut fresh: Vec<LatestOnset> = [lead, PHRASE_STREAM]
            .into_iter()
            .filter(|&i| steady && chart.latest[i].count > self.seen[i])
            .map(|i| chart.latest[i])
            .collect();
        self.seen = chart.latest.map(|l| l.count);
        fresh.sort_by(|a, b| a.time.total_cmp(&b.time));
        // Where the song has no drums here, a note never follows a beat hit within `HIT_GAP`.
        let gate = if chart.drum_local.is_some_and(|w| w < DRUMLESS_BELOW) {
            self.last_beat_hit
        } else {
            f64::NEG_INFINITY
        };
        let (mut hits, mut strength) = (0, 0.0f64);
        let drumless = chart.drum_local.is_some_and(|w| w < DRUMLESS_BELOW);
        for onset in fresh {
            if onset.strength >= CHART_HIT_MIN && onset.time - self.last_hit.max(gate) >= HIT_GAP {
                self.last_hit = onset.time;
                self.last_hit_drumless = drumless;
                hits += 1;
                strength = strength.max(onset.strength);
            }
        }
        (hits, strength)
    }

    /// A hit when the strongest live onset rises above [`LIVE_HIT_MIN`].
    fn live_onset(&mut self, rhythm: &Rhythm, song_time: f64, steady: bool) -> (u32, f64) {
        let onset = rhythm.kick.max(rhythm.snare).max(rhythm.hat);
        let rising = onset >= LIVE_HIT_MIN && !self.above;
        self.above = onset >= LIVE_HIT_MIN;
        if steady && rising && song_time - self.last_hit >= HIT_GAP {
            self.last_hit = song_time;
            return (1, onset);
        }
        (0, 0.0)
    }
}

/// The time constant (seconds) of `tempo` gliding to a new target: when the beat becomes
/// trusted or is lost, when the chart arrives, when the trusted tempo steps, and while it
/// follows `feel`.
pub const TEMPO_GLIDE: f64 = 1.0;
/// The loudness range (LU, EBU Tech 3342) that `dynamics` reads as one half: the median `lra` over
/// the development tracks (a normalisation of the song-level range, not a tuned fit). `dynamics`
/// is `lra / (lra + LRA_HALF)`: monotone, continuous, strictly inside 0 to 1.
pub const LRA_HALF: f64 = 5.57;
/// What `dynamics` says where no range was measured (no chart, a chart of version 1, silence): the
/// mapping's value at the dev median, `x / (x + m)` at `x = m`.
pub const DYNAMICS_UNKNOWN: f64 = 0.5;
/// The just noticeable difference of tempo as a share of the tempo (a Weber fraction: listeners
/// tell tempi apart from 2% to 6% apart, so the middle). A glide starts when the source of the
/// tempo switches (the beat becoming trusted or lost, the chart arriving or leaving) or its
/// target steps by more than this share in one frame, as when the tracker finds twice the tempo;
/// smaller changes are told as they come. A glide ends once `tempo` is within the same share of
/// its target, which no listener hears, or after [`TEMPO_GLIDE_TIME`] seconds.
pub const TEMPO_JND: f64 = 0.04;
pub const TEMPO_GLIDE_TIME: f64 = 5.0;
/// The most the motion speed `tempo` sways with the music's `feel` against the `feel` of its
/// section, as a factor: it runs from `1 / FEEL_SWAY` to `FEEL_SWAY` times the grid's speed, so
/// that a faster passage in a section moves 20 % faster at most and a slower one 20 % slower
/// (the same ratio each way, on a logarithmic scale). It also bounds how far a section's relative
/// `feel` scales the director's cadence cutting rate (see [`section_feel_sway`]).
pub const FEEL_SWAY: f64 = 1.2;
/// The tempo (bpm) told when nothing is known of how fast the music is.
const TEMPO_DEFAULT: f64 = 90.0;
/// The `feel` (Hz) anchors and tempos (bpm) they map to when there is no beat to trust:
/// a smooth log-tanh mapping through geometric center `sqrt(70 * 110)` that hits 70 bpm at 3 Hz
/// and 110 bpm at 7 Hz exactly.
const TEMPO_FEEL_LOW_HZ: f64 = 3.0;
const TEMPO_FEEL_HIGH_HZ: f64 = 7.0;
const TEMPO_FEEL_SLOW: f64 = 70.0;
const TEMPO_FEEL_FAST: f64 = 110.0;
/// Share of the intra-section `feel` deviation added to the inter-section contrast in
/// [`feel_sway`] (Class E visual feel parameter, analogous to `chart::LEVEL_RANK = 0.5`).
const FEEL_INTRA_SHARE: f64 = 0.5;
/// Without a beat to trust each hit moves `clock` on to the next whole beat, easing there in
/// twice this time (seconds): a cubic Hermite curve that ends on the beat at rest, from where the
/// clock is and as fast as it moves (see [`Signals::run_clock`]).
const CLOCK_STEP: f64 = 0.08;
/// The most `flow` moves on in a beat's time: the bands are about 1 on average and up to 4 on a
/// burst.
const FLOW_MAX: f64 = 3.0;
/// The fewest and the most beats a bar of `meter` has, and the meter without a chart.
const METER_MIN: f64 = chart_analyzer::MIN_LAG_BEATS;
const METER_MAX: f64 = chart_analyzer::MAX_LAG_BEATS;
const METER_DEFAULT: f64 = 4.0;
/// How long without a beat (in beats of the tempo) `locked` holds before it falls: one and a half
/// periods, the edge at which a beat that would have come on time is half a period late.
pub const LOCK_BEATS: f64 = 1.5;
/// The time constant (seconds) of `locked` following its raw value.
const LOCK_SMOOTH: f64 = 0.3;
/// How many bars before the end of a section `drive` starts to ramp towards the next section's
/// energy, and how many seconds when there is no beat to count bars with.
pub const DRIVE_BARS: f64 = 4.0;
pub const DRIVE_SECONDS: f64 = 8.0;
/// The time constants (seconds) of `drive` with a chart (only to round the steps at the edges of
/// sections) and without (the loudness, slowly).
const DRIVE_SMOOTH_CHART: f64 = 0.3;
const DRIVE_SMOOTH_LIVE: f64 = 1.5;
/// The time constant (seconds) of `intensity`, and the live energy (about 1 on average) that
/// stands for 0 and the span up to 1 when there is no chart.
const INTENSITY_SMOOTH: f64 = 0.8;
/// Without a chart, the rank of the slow energy among what the song has had: the time-weighted
/// empirical distribution of it, forgetting with this time constant (seconds), so a new song takes
/// over within minutes (see [`LevelHistory`]).
const LEVEL_MEMORY: f64 = 180.0;
const INTENSITY_ENERGY_FLOOR: f64 = 0.6;
const INTENSITY_ENERGY_SPAN: f64 = 1.0;
/// A section whose energy is more than this above the one before is a lift: a cue of 1 rather
/// than 0.5.
pub const CUE_LIFT: f64 = 0.1;
/// Every this many bars since the last cue is a cue while the beat is locked, chart or not
/// (strength [`CUE_BAR_STRENGTH`]: a chart with one long section still gets them), and the time
/// (seconds) since the last cue after which the next hit is one when the beat is not locked
/// (strength [`CUE_IDLE_STRENGTH`]).
pub const CUE_BARS: u32 = 8;
pub const CUE_IDLE: f64 = 16.0;
pub(crate) const CUE_BAR_STRENGTH: f64 = 0.3;
pub(crate) const CUE_IDLE_STRENGTH: f64 = 0.2;
/// The strength of the cue of a section start that lifts the energy, and of one that does not (the two other members of the set of cue strengths).
#[inline]
pub(crate) fn section_cue_strengths() -> [f64; 2] {
    [1.0, 0.5]
}
/// The `locked` from which the beat counts as steady enough to count bars for cues.
const CUE_LOCKED: f64 = crate::switching::FOLLOWED as f64;
/// The least time (seconds) between two cues: a later one is dropped.
pub const CUE_GAP: f64 = 4.0;
/// The time constant (seconds) of `cue` fading.
const CUE_DECAY: f64 = 1.0;
/// Without a chart, a melody note is `mids` rising this far above its own slow average; it
/// arms again once the rise is below half of it.
pub const NOTE_RISE: f64 = 0.35;
/// The time constant (seconds) of the slow average of `mids` the rise is measured against.
const NOTE_SLOW: f64 = 0.6;
/// The least time (seconds) between two notes.
pub const NOTE_GAP: f64 = 0.1;
/// The weakest note strength told from a rise, and the weakest onset of the chart's harmonic
/// stream that is a note (the others are ornaments).
const NOTE_MIN_STRENGTH: f64 = 0.4;
const CHART_NOTE_MIN: f64 = 0.3;
/// The stream of the chart (an index into [`ChartState::latest`]) whose onsets are notes: the
/// harmonic one.
const NOTE_STREAM: usize = 3;
/// The time constant (seconds) of `note` fading.
const NOTE_DECAY: f64 = 0.2;
/// The time constants (seconds) of the bands `band_low`, `band_mid` and `band_high` rising and
/// falling: quick to rise so that a hit shows, slow to fall so that it does not flicker.
const BAND_ATTACK: f64 = 0.03;
const BAND_RELEASE: f64 = 0.2;
/// An impact is the low onset rising above this level (1 is as strong as the recent strongest)
/// while `drive` is above [`IMPACT_DRIVE`], at least [`IMPACT_GAP`] seconds after the last.
pub const IMPACT_LEVEL: f64 = 0.95;
pub const IMPACT_DRIVE: f64 = 0.55;
pub const IMPACT_GAP: f64 = 6.0;
/// The time constant (seconds) of `impact` fading.
const IMPACT_DECAY: f64 = 0.35;

/// The wall seconds of a frame as the signals count them: 0 for a time that is not finite or goes
/// back.
fn frame_seconds(wall_dt: f64) -> f64 {
    if wall_dt.is_finite() {
        wall_dt.max(0.0)
    } else {
        0.0
    }
}

/// What [`Signals::tick`] looks at in one frame, besides the raw [`MusicValues`].
pub struct SignalInput<'a> {
    /// Whether the beat is to be trusted ([`super::inputs::beat_trusted`]).
    pub trusted: bool,
    pub chart: Option<&'a ChartState>,
    pub rhythm: &'a Rhythm,
    /// The song time, and the wall seconds since the last frame.
    pub song_time: f64,
    pub wall_dt: f64,
}

/// The time the music spent at each slow energy, a 1024-level empirical distribution with a
/// Fenwick tree over it, so that the share of the time below a level is one prefix sum. It
/// forgets with the time constant [`LEVEL_MEMORY`] by weighting a sample of `d` seconds heard `age`
/// seconds into the history by `d e^(age / LEVEL_MEMORY)`, which ranks the same as multiplying
/// all that went before by `e^(-d / LEVEL_MEMORY)`; when the exponent passes 500 (the weights
/// reach 1e217, f64 has 1e308) all are scaled back down and `age` starts again.
#[derive(Clone, Debug)]
struct LevelHistory {
    weight: Vec<f64>,
    tree: Vec<f64>,
    total: f64,
    age: f64,
}

/// How many levels the energy, 0 to 1, is told apart in: ten bits, a step of under a thousandth.
const LEVELS: usize = 1024;
/// The exponent of the weight of a new sample at which the history is scaled back down.
const LEVEL_RESCALE: f64 = 500.0;

impl Default for LevelHistory {
    fn default() -> Self {
        Self {
            weight: vec![0.0; LEVELS],
            tree: vec![0.0; LEVELS + 1],
            total: 0.0,
            age: 0.0,
        }
    }
}

impl LevelHistory {
    fn level(energy: f64) -> usize {
        ((energy * LEVELS as f64) as usize).min(LEVELS - 1)
    }

    fn add_at(&mut self, level: usize, weight: f64) {
        self.weight[level] += weight;
        self.total += weight;
        let mut i = level + 1;
        while i <= LEVELS {
            self.tree[i] += weight;
            i += i.isolate_lowest_one();
        }
    }

    /// The weight of the levels below `level`.
    fn below(&self, level: usize) -> f64 {
        let mut sum = 0.0;
        let mut i = level;
        while i > 0 {
            sum += self.tree[i];
            i -= i.isolate_lowest_one();
        }
        sum
    }

    /// Hears `seconds` of the music at `energy`, and says its rank: the share of the time spent
    /// below it plus half of that at it (0.5 before anything was heard).
    fn hear(&mut self, energy: f64, seconds: f64) -> f64 {
        let level = Self::level(energy);
        if seconds > 0.0 {
            self.age += seconds;
            self.add_at(level, seconds * (self.age / LEVEL_MEMORY).exp());
            if self.age / LEVEL_MEMORY > LEVEL_RESCALE {
                let scale = (-self.age / LEVEL_MEMORY).exp();
                self.weight.iter_mut().for_each(|w| *w *= scale);
                // The tree and the total are built again from the weights (O(levels)), so that
                // no rounding of the sums before carries over from one rescale to the next.
                self.tree.fill(0.0);
                for level in 0..LEVELS {
                    let i = level + 1;
                    self.tree[i] += self.weight[level];
                    let parent = i + i.isolate_lowest_one();
                    if parent <= LEVELS {
                        self.tree[parent] += self.tree[i];
                    }
                }
                self.total = self.weight.iter().sum();
                self.age = 0.0;
            }
        }
        if self.total > 0.0 {
            (self.below(level) + 0.5 * self.weight[level]) / self.total
        } else {
            0.5
        }
    }
}

/// `x` moving towards `target` over `dt` seconds with time constant `tau`.
fn approach(x: f64, target: f64, dt: f64, tau: f64) -> f64 {
    x + (target - x) * (1.0 - (-dt / tau).exp())
}

/// The cubic Hermite ease from `from` (moving at `speed`) to `to` (at rest) over twice
/// [`CLOCK_STEP`], `age` seconds in: the position and the speed. The start speed is held to
/// `3 (to - from) / T`, the most a curve that ends at rest can have without overshooting
/// (Fritsch and Carlson), and not below 0 so that it never goes back. It is at `to`, exactly, from `T` on.
fn hermite_ease(from: f64, speed: f64, to: f64, age: f64) -> (f64, f64) {
    let span = 2.0 * CLOCK_STEP;
    if age >= span {
        return (to, 0.0);
    }
    let s = (age / span).max(0.0);
    let v0 = speed.clamp(0.0, (3.0 * (to - from) / span).max(0.0));
    let (s2, s3) = (s * s, s * s * s);
    let x = (2.0 * s3 - 3.0 * s2 + 1.0) * from
        + (s3 - 2.0 * s2 + s) * span * v0
        + (-2.0 * s3 + 3.0 * s2) * to;
    let v = ((6.0 * s2 - 6.0 * s) * from
        + (3.0 * s2 - 4.0 * s + 1.0) * span * v0
        + (-6.0 * s2 + 6.0 * s) * to)
        / span;
    (x, v)
}

/// The tempo (bpm) that a `feel` (Hz) stands for when no beat is to be trusted: a smooth log-tanh
/// curve around the geometric center of [`TEMPO_FEEL_SLOW`] and [`TEMPO_FEEL_FAST`] that hits them
/// exactly at [`TEMPO_FEEL_LOW_HZ`] and [`TEMPO_FEEL_HIGH_HZ`].
fn tempo_from_feel(feel: f64) -> f64 {
    if !feel.is_finite() || feel <= 0.0 {
        return TEMPO_DEFAULT;
    }
    let t0 = (TEMPO_FEEL_SLOW * TEMPO_FEEL_FAST).sqrt();
    let ln_f0 = 0.5 * (TEMPO_FEEL_LOW_HZ.ln() + TEMPO_FEEL_HIGH_HZ.ln());
    let half_span = 0.5 * (TEMPO_FEEL_HIGH_HZ.ln() - TEMPO_FEEL_LOW_HZ.ln());
    let amp = 0.5 * (TEMPO_FEEL_FAST.ln() - TEMPO_FEEL_SLOW.ln()) / 1.0_f64.tanh();
    t0 * (amp * ((feel.ln() - ln_f0) / half_span).tanh()).exp()
}

/// The factor the motion speed sways by from the music's `feel`, its smoothed section feel
/// `section_feel`, and the song's `song_feel` (all Hz), scaled by `audible` (0 to 1): inter-section
/// contrast plus [`FEEL_INTRA_SHARE`] times intra-section deviation, each past a [`TEMPO_JND`]
/// dead zone, softly bounded by `tanh` to `(1 / FEEL_SWAY, FEEL_SWAY)`. All log-ratios use
/// `a.ln() - b.ln()` so finite extreme inputs never overflow to `NaN`.
fn feel_sway(feel: f64, section_feel: f64, song_feel: f64, audible: f64) -> f64 {
    let known = |v: f64| v.is_finite() && v > 0.0;
    let aud = if audible.is_finite() {
        audible.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let dead = (1.0 + TEMPO_JND).ln();
    let limit = FEEL_SWAY.ln();
    let deadzone = |x: f64| x.signum() * (x.abs() - dead).max(0.0);
    let softclip = |x: f64| limit * (x / limit).tanh();
    if known(section_feel) {
        let ln_inter = if known(song_feel) {
            deadzone(section_feel.ln() - song_feel.ln())
        } else {
            0.0
        };
        let ln_intra = if known(feel) {
            deadzone(feel.ln() - section_feel.ln())
        } else {
            0.0
        };
        let raw = aud * (ln_inter + FEEL_INTRA_SHARE * ln_intra);
        softclip(raw).exp()
    } else if known(feel) && known(song_feel) {
        let ln_intra = deadzone(feel.ln() - song_feel.ln());
        softclip(aud * FEEL_INTRA_SHARE * ln_intra).exp()
    } else {
        1.0
    }
}

/// The inter-section `feel` sway factor (inside `[1 / FEEL_SWAY, FEEL_SWAY]`, strictly inside
/// `(1 / FEEL_SWAY, FEEL_SWAY)` for moderate ratios): 1 when either `feel` is unknown, inside
/// one [`TEMPO_JND`] of equal, or silenced by `audible` (`audible <= 0.0`; non-finite `audible`
/// falls back to `1.0`, as in [`feel_sway`]).
pub(crate) fn section_feel_sway(section_feel: f64, song_feel: f64, audible: f64) -> f64 {
    feel_sway(section_feel, section_feel, song_feel, audible)
}

/// A tempo (bpm) that is told as it comes, and glides to a new target when the source switches
/// or the target steps.
#[derive(Clone, Debug)]
struct TempoGlide {
    value: f64,
    /// The target and the source (trusted, chart) of the last frame, and the glide time left.
    target: f64,
    source: (bool, bool),
    glide: f64,
}

impl Default for TempoGlide {
    fn default() -> Self {
        Self {
            value: TEMPO_DEFAULT,
            target: TEMPO_DEFAULT,
            source: (false, false),
            glide: 0.0,
        }
    }
}

impl TempoGlide {
    /// Moves on by a frame of `dt` seconds towards `target`: told as it comes while `trusted`,
    /// unless a glide is on; followed with a time constant of [`TEMPO_GLIDE`] otherwise.
    fn follow(
        &mut self,
        target: f64,
        source: (bool, bool),
        trusted: bool,
        first: bool,
        dt: f64,
        elapsed: f64,
    ) {
        // A target that is not a number would stay in `value` for good (every later frame
        // approaches or compares to it), and a frame time that is not finite would do the same.
        if !target.is_finite() {
            return;
        }
        let finite = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let (dt, elapsed) = (finite(dt), finite(elapsed));
        if first {
            (self.value, self.glide) = (target, 0.0);
        } else {
            if source != self.source || (target - self.target).abs() > TEMPO_JND * self.target.abs()
            {
                self.glide = TEMPO_GLIDE_TIME;
            }
            if self.glide > 0.0 {
                self.value = approach(self.value, target, dt, TEMPO_GLIDE);
                self.glide -= elapsed;
                if self.glide <= 0.0 || (target - self.value).abs() <= TEMPO_JND * target.abs() {
                    (self.value, self.glide) = (target, 0.0);
                }
            } else if trusted {
                self.value = target;
            } else {
                self.value = approach(self.value, target, dt, TEMPO_GLIDE);
            }
        }
        (self.target, self.source) = (target, source);
    }
}

/// Makes the signals of [`MusicValues`] from the raw values. Tick it once per frame, after the
/// raw values and the hits are filled in.
#[derive(Clone, Debug)]
pub struct Signals {
    /// The song time of the last frame, and whether it had a chart.
    time: Option<f64>,
    chart: bool,
    /// Wall seconds since the first frame, the clock of every gap and idle time.
    now: f64,
    /// `tempo` (the motion speed) and the length of a beat, each gliding to its target.
    tempo: TempoGlide,
    beat_tempo: TempoGlide,
    /// The factor `tempo` is swayed by (see [`feel_sway`]), low-passed; 1 without a trusted beat.
    sway: f64,
    /// The beat clock, the whole beat it eases to after a hit while there is no beat to trust,
    /// and whether the last frame had a beat to trust.
    clock: f64,
    clock_target: f64,
    clock_trusted: bool,
    /// The divisor the clock counted its beats by on the last trusted frame (1 unless the song is
    /// shown slow): a change of it (a section of another pace) aligns the clock to the new bar.
    clock_div: f64,
    /// The ease to `clock_target`: where it started, how fast the clock moved then (beats per
    /// second) and how long ago.
    clock_from: f64,
    clock_speed: f64,
    clock_age: f64,
    flow: f64,
    /// `dynamics`, gliding to the range of the song (see [`Signals::follow_dynamics`]).
    dynamics: f64,
    /// Wall seconds since the last frame with a beat, and `locked`.
    since_beat: f64,
    locked: f64,
    drive: f64,
    intensity: f64,
    /// The time spent at each slow energy, forgetting slowly: what the level ranks the energy by
    /// without a chart.
    heard: LevelHistory,
    /// The energy of the section as of the last frame, to compare the next one against.
    section_energy: f64,
    last_cue: f64,
    bars_since_cue: u32,
    cue: f64,
    /// Onsets of the chart's harmonic stream seen so far, the song time of the last chart note,
    /// the wall time of the last live note, the slow average of `mids`, whether a live note may
    /// fire and the envelope `note`.
    notes_seen: usize,
    last_chart_note: f64,
    last_live_note: f64,
    mids_slow: Option<f64>,
    note_armed: bool,
    note: f64,
    bands: [f64; 3],
    impact_above: bool,
    last_impact: f64,
    impact: f64,
    flash: FlashLimiter,
}

impl Default for Signals {
    fn default() -> Self {
        Self {
            time: None,
            chart: false,
            now: 0.0,
            tempo: TempoGlide::default(),
            beat_tempo: TempoGlide::default(),
            sway: 1.0,
            clock: 0.0,
            clock_target: 0.0,
            clock_trusted: false,
            clock_div: 1.0,
            clock_from: 0.0,
            clock_speed: 0.0,
            clock_age: 2.0 * CLOCK_STEP,
            flow: 0.0,
            dynamics: DYNAMICS_UNKNOWN,
            since_beat: f64::INFINITY,
            locked: 0.0,
            drive: 0.0,
            intensity: 0.0,
            heard: LevelHistory::default(),
            section_energy: 0.0,
            last_cue: f64::NEG_INFINITY,
            bars_since_cue: 0,
            cue: 0.0,
            notes_seen: 0,
            last_chart_note: f64::NEG_INFINITY,
            last_live_note: f64::NEG_INFINITY,
            mids_slow: None,
            note_armed: true,
            note: 0.0,
            bands: [0.0; 3],
            impact_above: false,
            last_impact: f64::NEG_INFINITY,
            impact: 0.0,
            flash: FlashLimiter::default(),
        }
    }
}

impl Signals {
    /// Fills in the signals of `m`, whose raw values (and `hits`) are final.
    pub fn tick(&mut self, input: &SignalInput, m: &mut MusicValues) {
        let first = self.time.is_none();
        let has_chart = input.chart.is_some();
        let steady = self.time.is_some_and(|before| {
            (0.0..=HIT_MAX_FRAME).contains(&(input.song_time - before)) && self.chart == has_chart
        });
        // The music heard since the last frame: none in a pause (the song time stands still), a
        // seek or a new song.
        let song_dt = match self.time {
            Some(before) if steady => input.song_time - before,
            _ => 0.0,
        };
        // A song time that is not a number is no time: the next frame has none before it.
        self.time = input.song_time.is_finite().then_some(input.song_time);
        self.chart = has_chart;
        // Two clocks of the wall time: the fades take at most [`MAX_WALL_DT`] of a frame (past it
        // they are over), and what counts time (the cooldowns, the glide, the beats since the last
        // beat, the phases of `clock` and `flow`) takes all of it.
        // A frame time that is not finite counts nothing: an infinite one would put `now` out of
        // reach of every cooldown for good.
        let elapsed = frame_seconds(input.wall_dt);
        let dt = elapsed.min(MAX_WALL_DT);
        self.now += elapsed;
        if !steady {
            self.last_chart_note = f64::NEG_INFINITY;
        }

        // How long the bar is in quarter notes, which `clock` counts: the beats to the bar times
        // the length of a beat, whole in x/4. A state that `Chart::at` did not make has no
        // length of a beat and counts beats.
        // A song shown at half its beat counts the bar in pairs of beats (`div`), so the bar lasts
        // as long as it did and `clock` keeps the phase of `beat`.
        let div = visual_pace_divisor(input.chart);
        let meter = match input.chart {
            Some(c) if c.bar_quarters.is_finite() && c.bar_quarters > 0.0 => {
                (c.bar_quarters / div).clamp(METER_MIN / 2.0, METER_MAX)
            }
            Some(_) if m.beats_per_bar.is_finite() && m.beats_per_bar > 0.0 => {
                f64::from(m.beats_per_bar)
                    .round()
                    .clamp(METER_MIN / 2.0, METER_MAX)
            }
            _ => METER_DEFAULT,
        };
        self.follow_tempo(input, m, first, dt, elapsed);
        // A seek or the chart arriving or leaving changes what the beat counts from.
        // The clock counts the shown beats, so it aligns to the shown bar (`meter`); a change of
        // gear (see `clock_div`) aligns it again, to the bar of the new gear.
        self.run_clock(input, meter, div, m.hits, !steady, elapsed);
        self.follow_lock(input, m, dt, elapsed);
        self.follow_energy(input, m, meter, first, dt);
        let cues = self.cues(input, m, steady, dt);
        let impacts = self.impacts(input, m, steady, dt);
        let notes = self.notes(input, m, steady, dt);
        self.follow_bands(m, dt);
        self.follow_flow(elapsed);
        self.follow_dynamics(input, first, dt);
        self.section_energy = f64::from(m.section_energy);

        m.tempo = self.tempo.value as f32;
        m.beat_tempo = self.beat_tempo.value as f32;
        m.clock = self.clock as f32;
        m.meter = meter as f32;
        m.locked = self.locked as f32;
        m.drive = self.drive as f32;
        m.intensity = self.intensity as f32;
        m.level = self.level(input, m, song_dt) as f32;
        m.cues = cues;
        m.cue = self.cue as f32;
        m.cue_in = if has_chart { m.section_left } else { -1.0 };
        m.notes = notes;
        m.note = self.note as f32;
        m.band_low = self.bands[0] as f32;
        m.band_mid = self.bands[1] as f32;
        m.band_high = self.bands[2] as f32;
        m.impacts = impacts;
        m.impact = self.impact as f32;
        m.flow = self.flow as f32;
        m.build = input.chart.map_or(0.0, |c| c.anticipation.clamp(0.0, 1.0)) as f32;
        m.dynamics = self.dynamics.clamp(0.0, 1.0) as f32;
    }

    /// `dynamics`: how widely the loudness of this song moves, 0 to 1, from the chart's loudness
    /// range: `lra / (lra + LRA_HALF)`. Where no range was measured (no chart, a chart of version
    /// 1 or a silent song, which read `lra` 0) it is [`DYNAMICS_UNKNOWN`]. The range is a
    /// property of the song, so within one the target never moves and a seek changes nothing; when
    /// the source switches (the chart arrives or goes, a new song) it glides with the time
    /// constant of the tempo ([`TEMPO_GLIDE`]).
    fn follow_dynamics(&mut self, input: &SignalInput, first: bool, dt: f64) {
        let target = match input.chart {
            Some(chart) if chart.lra > 0.0 => chart.lra / (chart.lra + LRA_HALF),
            _ => DYNAMICS_UNKNOWN,
        };
        self.dynamics = if first {
            target
        } else {
            approach(self.dynamics, target, dt, TEMPO_GLIDE)
        };
    }

    /// `tempo` and `beat_tempo`. With a beat to trust, the beat's tempo is the local grid's
    /// `bpm` and the motion speed is that times `2^motion_octave` (the analyzer's choice of
    /// octave for the motion) times the sway of the `feel` against the section's (`feel_sway`;
    /// `beat_tempo` does not sway); otherwise both are what `feel` stands for. Each is told as it
    /// comes
    /// and glides to a new target when its source switches or the target steps (see
    /// [`TempoGlide`]), so neither jumps when the beat is lost; with no octave the two have the
    /// same input and are one.
    fn follow_tempo(
        &mut self,
        input: &SignalInput,
        m: &MusicValues,
        first: bool,
        dt: f64,
        elapsed: f64,
    ) {
        let source = (input.trusted, input.chart.is_some());
        let sway_for = |chart: &ChartState| {
            let f_sec = if chart.section_feel_smooth.is_finite() && chart.section_feel_smooth > 0.0
            {
                chart.section_feel_smooth
            } else {
                chart.section_feel
            };
            feel_sway(
                chart.feel,
                f_sec,
                chart.song_feel,
                chart.audible_smooth.unwrap_or(1.0),
            )
        };
        let target = match input.chart {
            Some(chart) if input.trusted => sway_for(chart),
            _ => 1.0,
        };
        self.sway = if first {
            target
        } else {
            approach(self.sway, target, dt, TEMPO_GLIDE)
        };
        let (beat, speed) = if input.trusted {
            let octave = input.chart.map_or(0, |chart| chart.motion_octave);
            let grid = f64::from(m.bpm);
            (grid, grid * 2f64.powi(octave) * self.sway)
        } else {
            let feel = match input.chart {
                Some(chart) if chart.song_feel.is_finite() && chart.song_feel > 0.0 => {
                    tempo_from_feel(chart.song_feel) * sway_for(chart)
                }
                _ => tempo_from_feel(f64::from(m.feel)),
            };
            (feel, feel)
        };
        self.beat_tempo
            .follow(beat, source, input.trusted, first, dt, elapsed);
        self.tempo
            .follow(speed, source, input.trusted, first, dt, elapsed);
    }

    /// `clock`: with a beat to trust it runs at the beat's tempo with the beat's phase, and when it
    /// gets one, or the beat counts from elsewhere after a seek or a chart (`realign`), it also
    /// takes its place in the bar (`meter`, the bar to align to: the shown bar, in the shown beats
    /// the clock counts, whose speed is `beat_tempo`, already told over `div` by `inputs::music`). Without one it does not make up a tempo: each hit moves it on to
    /// the next whole beat and it rests between hits, so that what steps on it steps on what is
    /// heard. It never goes back.
    fn run_clock(
        &mut self,
        input: &SignalInput,
        meter: f64,
        div: f64,
        hits: u32,
        realign: bool,
        dt: f64,
    ) {
        let div = if input.chart.is_some_and(|c| c.visual_pace_slow) {
            div.max(1.0)
        } else {
            1.0
        };
        let regeared = (div - self.clock_div).abs() > f64::EPSILON;
        self.clock_div = div;
        if input.trusted {
            // `beat_tempo` is already the shown tempo: `inputs::music` told the signals `bpm`
            // divided by `div`, so the clock must not divide it again.
            let mut clock = self.clock + dt * self.beat_tempo.value / 60.0;
            let beat = match input.chart {
                Some(c) if c.visual_pace_slow => c.visual_beat,
                _ => input.rhythm.beat,
            };
            let phase = beat - beat.floor();
            // The whole beat nearest the clock that keeps the phase of `beat`.
            let mut whole = (clock - phase).round();
            if !self.clock_trusted || realign || regeared {
                if meter.fract() == 0.0 {
                    let bar = meter as i64;
                    let ahead = (beat.floor() as i64 - whole as i64).rem_euclid(bar);
                    whole += ahead as f64;
                } else {
                    // A bar of a whole number of quarter notes and a half has no downbeat on
                    // the whole ones: the clock takes the beat's own whole number.
                    whole = beat.floor();
                }
            }
            clock = whole + phase;
            self.clock = clock.max(self.clock);
            self.clock_target = self.clock;
            (self.clock_from, self.clock_speed, self.clock_age) =
                (self.clock, 0.0, 2.0 * CLOCK_STEP);
        } else {
            if hits > 0 {
                // A hit in the middle of an ease starts the next from where the clock is, as fast
                // as it moves.
                self.clock_target = self.clock_target.floor() + f64::from(hits);
                (self.clock_from, self.clock_age) = (self.clock, 0.0);
            }
            self.clock_age += dt;
            (self.clock, self.clock_speed) = hermite_ease(
                self.clock_from,
                self.clock_speed,
                self.clock_target,
                self.clock_age,
            );
        }
        self.clock_trusted = input.trusted;
    }

    /// `flow`: moves on at the tempo, as much as the bands are loud against their average, so
    /// it slows in quiet passages and stops in silence.
    fn follow_flow(&mut self, dt: f64) {
        if !(self.tempo.value.is_finite() && dt.is_finite()) {
            return;
        }
        let activity = (self.bands.iter().sum::<f64>() / 3.0).clamp(0.0, FLOW_MAX);
        if !activity.is_finite() {
            return;
        }
        self.flow += dt * self.tempo.value / 60.0 * activity;
    }

    /// `locked`: the beat is trusted and was heard within the last [`LOCK_BEATS`] beats of the
    /// meter's grid. `m.beats` counts the beats of that grid and `m.bpm` is in quarter notes, so a
    /// beat lasts `bar_quarters / beats_per_bar` quarters (1 in 4/4, 1.5 in 9/8).
    fn follow_lock(&mut self, input: &SignalInput, m: &MusicValues, dt: f64, elapsed: f64) {
        if m.beats > 0 {
            self.since_beat = 0.0;
        } else {
            self.since_beat += elapsed;
        }
        let quarters = input
            .chart
            .filter(|c| c.bar_quarters > 0.0 && c.beats_per_bar > 0.0)
            .map_or(1.0, |c| c.bar_quarters / c.beats_per_bar);
        let raw = input.trusted
            && m.bpm > 0.0
            && self.since_beat < LOCK_BEATS * quarters * 60.0 / f64::from(m.bpm);
        self.locked = approach(self.locked, f64::from(u8::from(raw)), dt, LOCK_SMOOTH);
    }

    /// `drive` and `intensity`: the slow and the faster energy of the music.
    fn follow_energy(
        &mut self,
        input: &SignalInput,
        m: &MusicValues,
        meter: f64,
        first: bool,
        dt: f64,
    ) {
        let loudness = f64::from(m.loudness);
        let (drive, tau) = if input.chart.is_some() {
            let ramp = if input.trusted && m.bpm > 0.0 {
                DRIVE_BARS * meter * 60.0 / f64::from(m.bpm)
            } else {
                DRIVE_SECONDS
            };
            let r = (1.0 - f64::from(m.section_left) / ramp).clamp(0.0, 1.0);
            let (now, next) = (f64::from(m.section_energy), f64::from(m.next_energy));
            (now + (next - now) * r * r, DRIVE_SMOOTH_CHART)
        } else {
            (loudness, DRIVE_SMOOTH_LIVE)
        };
        let intensity = if input.chart.is_some() {
            loudness
        } else {
            ((f64::from(m.energy) - INTENSITY_ENERGY_FLOOR) / INTENSITY_ENERGY_SPAN).clamp(0.0, 1.0)
        };
        let drive = drive.clamp(0.0, 1.0);
        if first {
            (self.drive, self.intensity) = (drive, intensity);
        }
        self.drive = approach(self.drive, drive, dt, tau).clamp(0.0, 1.0);
        self.intensity = approach(self.intensity, intensity, dt, INTENSITY_SMOOTH).clamp(0.0, 1.0);
    }

    /// `level`: how high the section is in the song, half its loudness and half its rank. With a
    /// chart, the section's energy and its rank among the song's sections (both known ahead);
    /// without, the slow energy and its rank among what the song has had so far.
    fn level(&mut self, input: &SignalInput, m: &MusicValues, heard: f64) -> f64 {
        let (energy, rank) = match input.chart {
            Some(chart) => (f64::from(m.section_energy), chart.section_rank),
            None => (self.drive, self.heard.hear(self.drive, heard)),
        };
        section_level(energy, rank)
    }

    /// The cues of this frame, and `cue` fading or set. The first source that applies decides: a
    /// section of the chart; else, while the beat is locked, every [`CUE_BARS`] bars since the
    /// last cue; else the first hit (the beat's where it is trusted) after [`CUE_IDLE`] seconds without one. Neither of the last
    /// two comes within [`CUE_GAP`] before a section start the chart knows is coming: the gap
    /// would drop that section start for it.
    fn cues(&mut self, input: &SignalInput, m: &MusicValues, steady: bool, dt: f64) -> u32 {
        self.cue *= (-dt / CUE_DECAY).exp();
        let section = (input.chart.is_some() && m.sections > 0).then(|| {
            let lift = lifts(self.section_energy, f64::from(m.section_energy));
            if lift {
                section_cue_strengths()[0]
            } else {
                section_cue_strengths()[1]
            }
        });
        let section_soon =
            input.chart.is_some() && m.section_left > 0.0 && f64::from(m.section_left) < CUE_GAP;
        let strength = if section.is_some() {
            // A section start begins the count of bars again.
            self.bars_since_cue = 0;
            section
        } else if self.locked > CUE_LOCKED {
            self.bars_since_cue = self.bars_since_cue.saturating_add(m.bars);
            (self.bars_since_cue >= CUE_BARS).then_some(CUE_BAR_STRENGTH)
        } else {
            self.bars_since_cue = 0;
            // Cues read the hits as they were before the notes could make them where the song has
            // no drums: a trusted beat's, else the onsets'.
            let hits = if input.trusted { m.beats } else { m.hits };
            (hits > 0 && self.now - self.last_cue >= CUE_IDLE).then_some(CUE_IDLE_STRENGTH)
        };
        match strength {
            Some(_) if section.is_none() && section_soon => 0,
            Some(strength)
                if steady && self.now - self.last_cue >= CUE_GAP && self.flash.take(self.now) =>
            {
                self.last_cue = self.now;
                self.bars_since_cue = 0;
                self.cue = strength;
                1
            }
            _ => 0,
        }
    }

    /// The notes of this frame, and `note` fading or set: new onsets of the chart's harmonic
    /// stream, or a rise of `mids` above its slow average without a chart.
    fn notes(&mut self, input: &SignalInput, m: &MusicValues, steady: bool, dt: f64) -> u32 {
        self.note *= (-dt / NOTE_DECAY).exp();
        let mut found = None;
        if let Some(chart) = input.chart {
            let latest: LatestOnset = chart.latest[NOTE_STREAM];
            if steady
                && latest.count > self.notes_seen
                && latest.strength >= CHART_NOTE_MIN
                && latest.time - self.last_chart_note >= NOTE_GAP
                && self.flash.take(self.now)
            {
                self.last_chart_note = latest.time;
                found = Some(latest.strength);
            }
            self.notes_seen = latest.count;
        } else {
            self.notes_seen = 0;
            let mids = f64::from(m.mids);
            let slow = self.mids_slow.unwrap_or(mids);
            let rise = mids - slow;
            if rise < NOTE_RISE * 0.5 {
                self.note_armed = true;
            } else if self.note_armed && rise > NOTE_RISE && steady {
                self.note_armed = false;
                if self.now - self.last_live_note >= NOTE_GAP && self.flash.take(self.now) {
                    self.last_live_note = self.now;
                    found = Some((rise / (2.0 * NOTE_RISE)).clamp(NOTE_MIN_STRENGTH, 1.0));
                }
            }
            self.mids_slow = Some(approach(slow, mids, dt, NOTE_SLOW));
        }
        match found {
            Some(strength) => {
                self.note = strength;
                1
            }
            None => 0,
        }
    }

    /// `band_low`, `band_mid` and `band_high`: the live bands with a quick attack and a slow
    /// release.
    fn follow_bands(&mut self, m: &MusicValues, dt: f64) {
        let levels = [m.bass, m.mids, m.treble];
        for (band, level) in self.bands.iter_mut().zip(levels) {
            if !band.is_finite() {
                *band = 0.0;
            }
            let level = f64::from(level);
            // A level that is not a number says nothing: the band stays where it was.
            if !level.is_finite() {
                continue;
            }
            let tau = if level > *band {
                BAND_ATTACK
            } else {
                BAND_RELEASE
            };
            *band = approach(*band, level, dt, tau);
        }
    }

    /// The impacts of this frame, and `impact` fading or set.
    fn impacts(&mut self, input: &SignalInput, m: &MusicValues, steady: bool, dt: f64) -> u32 {
        self.impact *= (-dt / IMPACT_DECAY).exp();
        let onset = if input.chart.is_some() {
            f64::from(m.low)
        } else {
            input.rhythm.kick
        };
        let rising = onset > IMPACT_LEVEL && !self.impact_above;
        self.impact_above = onset > IMPACT_LEVEL;
        if steady
            && rising
            && self.drive > IMPACT_DRIVE
            && self.now - self.last_impact >= IMPACT_GAP
            && self.flash.take(self.now)
        {
            self.last_impact = self.now;
            self.impact = onset.clamp(0.0, 1.0);
            return 1;
        }
        0
    }
}

/// The window (seconds) and the count of the flash limiter: at most [`FLASH_COUNT`] cues (a
/// section's lift is a cue), impacts and notes together in any [`FLASH_WINDOW`] seconds of wall
/// time, closed at both ends; a fourth is dropped (its envelope is not raised). The count of
/// WCAG 2.2 SC 2.3.1 (3 flashes in any 1 s), applied to those three kinds of event. Hits
/// (`HIT_GAP`) and the director's hard cuts are outside this limiter. It is a signal-layer bound
/// on those events, not the pixel-level 10-degree luminance and red-flash test, which is a
/// separate track of the Flutter and shader side.
///
/// A cue the bar grid asks for and the limiter drops is asked for again on the next frame (the
/// count of bars is not cleared); an idle cue, an impact and a note that are dropped are gone.
pub const FLASH_WINDOW: f64 = 1.0;
pub const FLASH_COUNT: usize = 3;

/// Keeps the flash-capable events of [`Signals`] to [`FLASH_COUNT`] in any [`FLASH_WINDOW`]
/// seconds: the times of the last events granted. In a frame it grants in the order cue, impact,
/// note (`tick` makes them in that order), so that a burst of notes, the most frequent, cannot
/// starve a cue.
#[derive(Clone, Debug)]
struct FlashLimiter {
    times: [f64; FLASH_COUNT],
}

impl Default for FlashLimiter {
    fn default() -> Self {
        Self {
            times: [f64::NEG_INFINITY; FLASH_COUNT],
        }
    }
}

impl FlashLimiter {
    /// Whether an event at wall time `now` may fire; when it may, it is counted.
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    fn take(&mut self, now: f64) -> bool {
        // A time that is not finite is no time to count: it would stay in `times` and either
        // never leave the window or never enter it.
        if !now.is_finite() {
            return false;
        }
        // The oldest of the last three: when it is still inside the window, so are all three.
        let oldest = (0..FLASH_COUNT)
            .min_by(|&a, &b| self.times[a].total_cmp(&self.times[b]))
            .unwrap_or(0);
        if !(now - self.times[oldest] > FLASH_WINDOW) {
            return false;
        }
        self.times[oldest] = now;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::inputs::{EventCounter, Levels, beat_trusted, music};

    /// The wall time of one frame in these tests.
    const DT: f64 = 0.05;

    #[test]
    fn a_time_that_is_not_finite_never_opens_the_flash_window() {
        for bad in [f64::INFINITY, f64::NAN, f64::NEG_INFINITY] {
            let mut limiter = FlashLimiter::default();
            assert!(!limiter.take(bad), "{bad}");
            // It left nothing behind: the limit holds as if it had not been asked.
            assert!(limiter.take(0.0) && limiter.take(0.1) && limiter.take(0.2));
            assert!(!limiter.take(bad));
            assert!(!limiter.take(0.5), "{bad}");
            assert!(limiter.take(1.3));
        }
    }

    #[test]
    fn a_frame_time_that_is_not_finite_counts_nothing() {
        let rhythm = Rhythm::default();
        for bad in [f64::INFINITY, f64::NAN, f64::NEG_INFINITY] {
            let mut signals = Signals::default();
            let mut m = MusicValues::default();
            let mut at = 0.0;
            for wall_dt in [DT, bad, DT, DT] {
                at += DT;
                signals.tick(
                    &SignalInput {
                        trusted: false,
                        chart: None,
                        rhythm: &rhythm,
                        song_time: at,
                        wall_dt,
                    },
                    &mut m,
                );
            }
            assert!(signals.now.is_finite(), "{bad}");
            assert!(signals.flow.is_finite() && signals.tempo.value.is_finite());
            assert!((signals.now - 3.0 * DT).abs() < 1e-9, "{}", signals.now);
        }
    }

    #[test]
    fn a_song_time_that_is_not_finite_is_kept_out_of_the_signals() {
        let rhythm = Rhythm::default();
        let mut signals = Signals::default();
        let mut m = MusicValues::default();
        for song_time in [1.0, f64::NAN, f64::INFINITY, 1.1] {
            signals.tick(
                &SignalInput {
                    trusted: false,
                    chart: None,
                    rhythm: &rhythm,
                    song_time,
                    wall_dt: DT,
                },
                &mut m,
            );
            assert!(signals.time.is_none_or(f64::is_finite));
            assert!(signals.now.is_finite());
        }
    }

    #[test]
    fn a_band_level_that_is_not_a_number_does_not_reach_the_flow() {
        let mut signals = Signals::default();
        signals.tempo.value = 120.0;
        let loud = MusicValues {
            bass: 0.5,
            mids: 0.5,
            treble: 0.5,
            ..Default::default()
        };
        signals.follow_bands(&loud, DT);
        signals.follow_flow(DT);
        let flow = signals.flow;
        assert!(flow > 0.0);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let broken = MusicValues {
                bass: bad,
                mids: bad,
                treble: bad,
                ..loud
            };
            signals.follow_bands(&broken, DT);
            assert!(signals.bands.iter().all(|b| b.is_finite()), "{bad}");
            signals.follow_flow(DT);
            assert!(signals.flow.is_finite() && signals.flow >= flow, "{bad}");
        }
        // A band that already is not a number is let go, so the flow does not stay stuck.
        signals.bands = [f64::NAN; 3];
        signals.follow_bands(&loud, DT);
        assert!(signals.bands.iter().all(|b| b.is_finite()));
        let before = signals.flow;
        signals.follow_flow(DT);
        assert!(signals.flow.is_finite() && signals.flow > before);
    }

    #[test]
    fn a_tempo_target_that_is_not_a_number_is_not_followed() {
        let mut glide = TempoGlide::default();
        glide.follow(120.0, (true, true), true, true, DT, DT);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            glide.follow(bad, (true, true), true, false, DT, DT);
            assert_eq!(glide.value, 120.0);
            assert_eq!(glide.target, 120.0);
        }
        // A frame time that is not finite does not carry the value away either.
        for bad in [f64::NAN, f64::INFINITY] {
            glide.follow(90.0, (false, true), false, false, bad, bad);
            assert!(glide.value.is_finite() && glide.glide.is_finite(), "{bad}");
        }
        // Nor does it make the flow of the music jump or stop being a number.
        let mut signals = Signals::default();
        signals.tempo.value = f64::NAN;
        signals.follow_flow(DT);
        assert_eq!(signals.flow, 0.0);
        signals.tempo.value = 100.0;
        signals.follow_flow(f64::NAN);
        assert_eq!(signals.flow, 0.0);
    }

    /// The window is closed: events at 0, 0.1 and 0.2 s leave none for 1.0 s, so a closed window
    /// `[t, t + 1.0]` never holds more than three; one at 1.0 s waits until after it.
    #[test]
    fn the_flash_window_is_closed_at_both_ends() {
        let mut limiter = FlashLimiter::default();
        assert!(limiter.take(0.0) && limiter.take(0.1) && limiter.take(0.2));
        assert!(!limiter.take(0.5));
        assert!(!limiter.take(1.0));
        assert!(limiter.take(1.01));
    }

    /// A frame with a cue, an impact and a note to give has the places left in the window go in
    /// that order: with one place the cue has it; with two, the cue and the impact; the ones
    /// dropped do not raise their envelope.
    #[test]
    fn the_places_of_the_window_go_to_a_cue_then_an_impact_then_a_note() {
        for (used, want) in [(2, (1, 0, 0)), (1, (1, 1, 0))] {
            let mut rig = Rig::default();
            let loud = MusicValues {
                loudness: 0.9,
                mids: 1.0,
                ..Default::default()
            };
            let kick = |kick| Rhythm {
                kick,
                ..Default::default()
            };
            rig.hold(loud, None, &kick(0.0), 30.0);
            let now = rig.signals.now + DT;
            for i in 0..used {
                assert!(rig.signals.flash.take(now - 0.05 + 0.01 * f64::from(i)));
            }
            let all = MusicValues {
                mids: 1.6,
                hits: 1,
                ..loud
            };
            let m = rig.step(all, None, &kick(1.0));
            assert_eq!((m.cues, m.impacts, m.notes), want, "used {used}");
            assert_eq!(m.note == 0.0, want.2 == 0);
        }
    }

    /// The three mirrors hold the number of the constant they are defined as (the value the scene
    /// had before they were mirrors).
    #[test]
    fn the_meter_range_and_the_cue_lock_mirror_their_sources() {
        assert_eq!(METER_MIN, 2.0);
        assert_eq!(METER_MAX, 7.0);
        assert_eq!(CUE_LOCKED, 0.5);
    }

    /// A chart that has no beats and whose lead (stream 1, low) has had `count` onsets, the
    /// last at `time` with `strength`.
    fn beatless(count: usize, time: f64, strength: f64) -> ChartState {
        let mut chart = ChartState {
            lead: 1.0,
            ..Default::default()
        };
        chart.latest[0] = LatestOnset {
            count,
            time,
            strength,
        };
        chart
    }

    /// One frame of the counter at song time `t`, 16 ms of wall time after the last.
    fn frame(
        hits: &mut HitCounter,
        chart: Option<&ChartState>,
        rhythm: &Rhythm,
        t: f64,
    ) -> (u32, f32) {
        let trusted = beat_trusted(rhythm);
        hits.tick(&HitInput {
            beats: 0,
            trusted,
            chart,
            rhythm,
            song_time: t,
            wall_dt: 0.016,
        })
    }

    #[test]
    fn hits_fade_by_wall_time() {
        let mut hits = HitCounter::default();
        let rhythm = Rhythm::default();
        let input = |beats, wall_dt| HitInput {
            beats,
            trusted: true,
            chart: None,
            rhythm: &rhythm,
            song_time: 1.0,
            wall_dt,
        };
        assert_eq!(hits.tick(&input(1, 0.0)), (1, 1.0));
        let (n, hit) = hits.tick(&input(0, HIT_DECAY));
        assert_eq!(n, 0);
        assert!((f64::from(hit) - (-1.0f64).exp()).abs() < 1e-6);
    }

    #[test]
    fn several_beats_in_a_slow_frame_are_several_hits() {
        let mut hits = HitCounter::default();
        let rhythm = Rhythm::default();
        let (n, hit) = hits.tick(&HitInput {
            beats: 3,
            trusted: true,
            chart: None,
            rhythm: &rhythm,
            song_time: 5.0,
            wall_dt: 0.5,
        });
        assert_eq!((n, hit), (3, 1.0));
    }

    #[test]
    fn a_chart_without_beats_hits_on_the_leads_onsets() {
        let rhythm = Rhythm::default();
        let mut hits = HitCounter::default();
        assert_eq!(
            frame(&mut hits, Some(&beatless(0, 0.0, 0.0)), &rhythm, 1.0),
            (0, 0.0)
        );
        // A strong onset: one hit with its strength.
        let (n, hit) = frame(&mut hits, Some(&beatless(1, 1.02, 0.8)), &rhythm, 1.03);
        assert_eq!(n, 1);
        assert!((hit - 0.8).abs() < 0.01);
        // The same onset on the next frame is not new.
        assert_eq!(
            frame(&mut hits, Some(&beatless(1, 1.02, 0.8)), &rhythm, 1.05).0,
            0
        );
        // A weak one is left out; a strong one 0.1 s after the first is too close; one 0.3 s
        // after it counts.
        assert_eq!(
            frame(&mut hits, Some(&beatless(2, 1.1, 0.1)), &rhythm, 1.11).0,
            0
        );
        assert_eq!(
            frame(&mut hits, Some(&beatless(3, 1.12, 0.9)), &rhythm, 1.13).0,
            0
        );
        assert_eq!(
            frame(&mut hits, Some(&beatless(4, 1.4, 0.9)), &rhythm, 1.41).0,
            1
        );
    }

    #[test]
    fn without_a_lead_the_harmonic_stream_and_phrase_starts_hit() {
        let rhythm = Rhythm::default();
        let mut hits = HitCounter::default();
        let mut chart = ChartState::default();
        frame(&mut hits, Some(&chart), &rhythm, 1.0);
        // The low stream is not the lead: nothing.
        chart.latest[0] = LatestOnset {
            count: 1,
            time: 1.02,
            strength: 1.0,
        };
        assert_eq!(frame(&mut hits, Some(&chart), &rhythm, 1.03).0, 0);
        chart.latest[3] = LatestOnset {
            count: 1,
            time: 1.04,
            strength: 0.6,
        };
        assert_eq!(frame(&mut hits, Some(&chart), &rhythm, 1.05).0, 1);
        chart.latest[4] = LatestOnset {
            count: 1,
            time: 2.0,
            strength: 0.7,
        };
        assert_eq!(frame(&mut hits, Some(&chart), &rhythm, 2.01).0, 1);
    }

    #[test]
    fn a_slow_frame_with_two_onsets_apart_counts_each_stream() {
        let rhythm = Rhythm::default();
        let mut hits = HitCounter::default();
        let mut chart = beatless(0, 0.0, 0.0);
        frame(&mut hits, Some(&chart), &rhythm, 1.0);
        chart.latest[0] = LatestOnset {
            count: 2,
            time: 1.4,
            strength: 0.7,
        };
        chart.latest[4] = LatestOnset {
            count: 1,
            time: 1.1,
            strength: 0.9,
        };
        let (n, hit) = frame(&mut hits, Some(&chart), &rhythm, 1.5);
        assert_eq!(n, 2);
        assert!((hit - 0.9).abs() < 0.01);
    }

    #[test]
    fn seeking_or_the_chart_arriving_fires_no_onset() {
        let rhythm = Rhythm::default();
        let mut hits = HitCounter::default();
        frame(&mut hits, Some(&beatless(1, 1.0, 0.8)), &rhythm, 1.1);
        // A seek forwards over three onsets, then one backwards.
        assert_eq!(
            frame(&mut hits, Some(&beatless(4, 40.0, 0.8)), &rhythm, 40.1).0,
            0
        );
        assert_eq!(
            frame(&mut hits, Some(&beatless(2, 5.0, 0.8)), &rhythm, 5.1).0,
            0
        );
        // And the next onset after it counts again.
        assert_eq!(
            frame(&mut hits, Some(&beatless(3, 5.3, 0.8)), &rhythm, 5.35).0,
            1
        );
        // The chart arriving after the live tracker had the song.
        let mut hits = HitCounter::default();
        frame(&mut hits, None, &rhythm, 3.0);
        assert_eq!(
            frame(&mut hits, Some(&beatless(5, 3.0, 0.8)), &rhythm, 3.02).0,
            0
        );
    }

    #[test]
    fn an_unsure_tracker_hits_on_a_rising_onset_not_a_held_one() {
        let mut hits = HitCounter::default();
        let rhythm = |kick| Rhythm {
            kick,
            ..Default::default()
        };
        assert_eq!(frame(&mut hits, None, &rhythm(0.0), 1.0).0, 0);
        assert_eq!(frame(&mut hits, None, &rhythm(0.3), 1.02).0, 0);
        let (n, hit) = frame(&mut hits, None, &rhythm(0.9), 1.04);
        assert_eq!(n, 1);
        assert!((hit - 0.9).abs() < 0.01);
        // Still above, then fading, then a new one within the gap, then after it.
        assert_eq!(frame(&mut hits, None, &rhythm(0.8), 1.06).0, 0);
        assert_eq!(frame(&mut hits, None, &rhythm(0.1), 1.1).0, 0);
        assert_eq!(frame(&mut hits, None, &rhythm(0.9), 1.2).0, 0);
        assert_eq!(frame(&mut hits, None, &rhythm(0.1), 1.25).0, 0);
        assert_eq!(frame(&mut hits, None, &rhythm(0.9), 1.4).0, 1);
        // A seek is not a hit.
        frame(&mut hits, None, &rhythm(0.1), 1.45);
        assert_eq!(frame(&mut hits, None, &rhythm(0.9), 90.0).0, 0);
    }

    /// Feeds signals frames of [`DT`] seconds, the song time moving with the wall time.
    #[derive(Default)]
    struct Rig {
        signals: Signals,
        time: f64,
        first: bool,
    }

    impl Rig {
        /// One frame: `raw` has the values the signals read, `rhythm` the tracker's.
        fn step(
            &mut self,
            raw: MusicValues,
            chart: Option<&ChartState>,
            rhythm: &Rhythm,
        ) -> MusicValues {
            if self.first {
                self.time += DT;
            }
            self.first = true;
            self.jump(raw, chart, rhythm, self.time)
        }

        /// One frame at an arbitrary song time, as after a seek.
        fn jump(
            &mut self,
            mut raw: MusicValues,
            chart: Option<&ChartState>,
            rhythm: &Rhythm,
            time: f64,
        ) -> MusicValues {
            self.time = time;
            let trusted = beat_trusted(rhythm);
            if !trusted {
                raw.bpm = 0.0;
            }
            raw.beat = rhythm.beat as f32;
            self.signals.tick(
                &SignalInput {
                    trusted,
                    chart,
                    rhythm,
                    song_time: time,
                    wall_dt: DT,
                },
                &mut raw,
            );
            raw
        }

        /// `seconds` of the same frame; the last one's values.
        fn hold(
            &mut self,
            raw: MusicValues,
            chart: Option<&ChartState>,
            rhythm: &Rhythm,
            seconds: f64,
        ) -> MusicValues {
            let mut m = raw;
            for _ in 0..(seconds / DT).round() as usize {
                m = self.step(raw, chart, rhythm);
            }
            m
        }
    }

    /// A tracker that is sure of `bpm` and has counted to `beat`.
    fn beating(bpm: f64, beat: f64) -> Rhythm {
        Rhythm {
            bpm,
            beat,
            confidence: 0.9,
            ..Default::default()
        }
    }

    /// Raw values of a frame with the trusted tempo `bpm`.
    fn raw_bpm(bpm: f32) -> MusicValues {
        MusicValues {
            bpm,
            ..Default::default()
        }
    }

    /// A chart with sections, 4 beats to the bar and a trusted tempo.
    fn sectioned() -> ChartState {
        ChartState {
            bpm: 120.0,
            beats_per_bar: 4.0,
            ..Default::default()
        }
    }

    #[test]
    fn the_tempo_is_never_zero_and_is_the_trusted_bpm() {
        let mut rig = Rig::default();
        let nothing = Rhythm::default();
        assert_eq!(rig.step(MusicValues::default(), None, &nothing).tempo, 90.0);
        // A beat to trust: after the glide it is the tracker's tempo exactly, as it moves.
        let mut beat = 0.0;
        let mut m = MusicValues::default();
        for i in 0..120 {
            beat += DT * 2.0;
            m = rig.step(raw_bpm(120.0 + i as f32 * 0.1), None, &beating(120.0, beat));
            assert!(m.tempo > 0.0);
        }
        assert_eq!(m.tempo, 131.9);
    }

    /// What a rig tells for a chart whose grid is `bpm` and whose motion octave is `octave`, after
    /// `seconds`: the last frame's values, and how many whole beats `clock` went through.
    fn octave_run(bpm: f64, octave: i32, seconds: f64) -> (MusicValues, u32) {
        let mut rig = Rig::default();
        let (mut beat, mut m, mut steps) = (0.0, MusicValues::default(), 0);
        for _ in 0..(seconds / DT).round() as usize {
            beat += DT * bpm / 60.0;
            let chart = ChartState {
                bpm,
                beat,
                beats_per_bar: 4.0,
                motion_octave: octave,
                ..Default::default()
            };
            let before = m.clock.floor();
            m = rig.step(raw_bpm(bpm as f32), Some(&chart), &beating(bpm, beat));
            steps += u32::from(m.clock.floor() > before);
        }
        (m, steps)
    }

    #[test]
    fn a_motion_octave_doubles_the_tempo_and_leaves_the_beat_and_the_clock_on_the_grid() {
        let (flat, flat_steps) = octave_run(120.0, 0, 20.0);
        let (fast, fast_steps) = octave_run(120.0, 1, 20.0);
        // Where the octave is 0 the two are one.
        assert_eq!((flat.tempo, flat.beat_tempo), (120.0, 120.0));
        // Where it is 1 the motion is twice the grid, and a beat is the grid's.
        assert_eq!((fast.tempo, fast.beat_tempo), (240.0, 120.0));
        // The clock steps once per grid beat (2 a second at 120 bpm), as it does without an octave.
        assert_eq!(fast.clock, flat.clock);
        assert_eq!(fast_steps, flat_steps);
        assert!((39..=41).contains(&fast_steps), "{fast_steps}");
        // A slower motion than the grid is as good.
        let (slow, _) = octave_run(120.0, -1, 20.0);
        assert_eq!((slow.tempo, slow.beat_tempo), (60.0, 120.0));
    }

    #[test]
    fn the_feel_sway_is_one_where_the_feel_is_the_sections_or_unknown() {
        assert_eq!(feel_sway(3.1, 3.1, 3.1, 1.0), 1.0);
        assert_eq!(feel_sway(3.1, 3.1, 0.0, 1.0), 1.0);
        for (feel, section) in [
            (0.0, 3.0),
            (3.0, 0.0),
            (f64::NAN, 3.0),
            (3.0, f64::NAN),
            (f64::INFINITY, 3.0),
            (3.0, f64::INFINITY),
            (-1.0, 3.0),
            (3.0, -1.0),
        ] {
            assert_eq!(feel_sway(feel, section, 0.0, 1.0), 1.0, "{feel} {section}");
        }
        // Inside one JND of equal nothing sways.
        for ratio in [0.9616, 0.99, 1.0, 1.01, 1.0399] {
            assert_eq!(feel_sway(3.0 * ratio, 3.0, 0.0, 1.0), 1.0, "{ratio}");
        }
        // Soft-clipped by tanh: strictly inside (1 / FEEL_SWAY, FEEL_SWAY) at moderate ratios and
        // approaching the limits at extreme ones.
        let hi = feel_sway(300.0, 3.0, 0.0, 1.0);
        let lo = feel_sway(0.03, 3.0, 0.0, 1.0);
        assert!(hi <= FEEL_SWAY && (hi - FEEL_SWAY).abs() < 1e-9, "{hi}");
        assert!(
            lo >= 1.0 / FEEL_SWAY && (lo - 1.0 / FEEL_SWAY).abs() < 1e-9,
            "{lo}"
        );
        assert!(feel_sway(6.0, 3.0, 0.0, 1.0) < FEEL_SWAY);
        assert!(feel_sway(1.5, 3.0, 0.0, 1.0) > 1.0 / FEEL_SWAY);
        // Zero-section chart matches a single-section chart (both use FEEL_INTRA_SHARE = 0.5).
        assert_eq!(feel_sway(4.5, 0.0, 3.0, 0.8), feel_sway(4.5, 3.0, 3.0, 0.8));
        // Monotone, and continuous at the edge of the dead zone.
        let mut last = 0.0;
        for k in 1..400 {
            let v = feel_sway(f64::from(k) * 0.02, 3.0, 0.0, 1.0);
            assert!(
                v >= last && (1.0 / FEEL_SWAY..=FEEL_SWAY).contains(&v),
                "{k}"
            );
            last = v;
        }
        for edge in [1.0 + TEMPO_JND, 1.0 / (1.0 + TEMPO_JND)] {
            let (a, b) = (
                feel_sway(3.0 * edge * (1.0 - 1e-12), 3.0, 0.0, 1.0),
                feel_sway(3.0 * edge * (1.0 + 1e-12), 3.0, 0.0, 1.0),
            );
            assert!((a - b).abs() < 1e-9, "{edge}: {a} {b}");
        }
    }

    /// A trusted 120 bpm song of `seconds` in frames of `dt`, its `feel` `feel(t)` against a
    /// section that feels 3 Hz; each frame's values.
    fn swayed(seconds: f64, dt: f64, feel: impl Fn(f64) -> f64) -> Vec<(MusicValues, f64)> {
        let mut signals = Signals::default();
        let mut beat = 0.0;
        let mut out = vec![];
        let steps = (seconds / dt).round() as usize;
        for k in 0..steps {
            let t = k as f64 * dt;
            beat += dt * 2.0;
            let chart = ChartState {
                bpm: 120.0,
                beat,
                beats_per_bar: 4.0,
                feel: feel(t),
                section_feel: 3.0,
                ..Default::default()
            };
            let rhythm = beating(120.0, beat);
            let mut m = MusicValues {
                bpm: 120.0,
                beat: beat as f32,
                feel: chart.feel as f32,
                bass: 1.0,
                mids: 1.0,
                treble: 1.0,
                ..Default::default()
            };
            signals.tick(
                &SignalInput {
                    trusted: true,
                    chart: Some(&chart),
                    rhythm: &rhythm,
                    song_time: t,
                    wall_dt: dt,
                },
                &mut m,
            );
            out.push((m, t));
        }
        out
    }

    #[test]
    fn the_sway_moves_tempo_and_flow_only() {
        let swung = swayed(40.0, DT, |t| 3.0 * (1.1 + 0.5 * (t * 0.7).sin()));
        let still = swayed(40.0, DT, |_| 3.0);
        let mut differs = (false, false);
        for ((a, _), (b, _)) in swung.iter().zip(&still) {
            assert_eq!(a.beat_tempo.to_bits(), b.beat_tempo.to_bits());
            assert_eq!(a.clock.to_bits(), b.clock.to_bits());
            assert_eq!(a.meter.to_bits(), b.meter.to_bits());
            assert_eq!(a.locked.to_bits(), b.locked.to_bits());
            assert_eq!((a.beats, a.bars, a.hits), (b.beats, b.bars, b.hits));
            assert_eq!(b.tempo, 120.0);
            assert!(
                (100.0 - 1e-9..=144.0 + 1e-9).contains(&f64::from(a.tempo)),
                "{}",
                a.tempo
            );
            differs.0 |= a.tempo != b.tempo;
            differs.1 |= a.flow != b.flow;
        }
        assert!(differs.0 && differs.1);
    }

    #[test]
    fn a_feel_sway_never_steps_the_tempo_by_a_jnd_in_a_frame() {
        let want_lo = 120.0 * feel_sway(1.5, 3.0, 0.0, 1.0);
        let want_hi = 120.0 * feel_sway(6.0, 3.0, 0.0, 1.0);
        // The feel steps from half the section's to twice it, once the sway has settled.
        for dt in [1.0 / 60.0, 1.0 / 15.0] {
            let run = swayed(30.0, dt, |t| if t < 10.0 { 1.5 } else { 6.0 });
            let tempos: Vec<f64> = run.iter().map(|(m, _)| f64::from(m.tempo)).collect();
            assert!((tempos[(9.0 / dt) as usize] - want_lo).abs() < 0.1);
            assert!((tempos.last().unwrap() - want_hi).abs() < 0.1);
            for w in tempos.windows(2) {
                assert!((w[1] - w[0]).abs() < TEMPO_JND * w[1], "{dt}: {w:?}");
            }
        }
        // A frame of 0.2 s may start a glide, which still goes straight to the target.
        let run = swayed(30.0, 0.2, |t| if t < 10.0 { 1.5 } else { 6.0 });
        let tempos: Vec<f64> = run.iter().map(|(m, _)| f64::from(m.tempo)).collect();
        let from = (10.0 / 0.2) as usize;
        for w in tempos[from..].windows(2) {
            assert!(w[1] >= w[0] - 1e-9, "{w:?}");
        }
        assert!(tempos.iter().all(|&t| t <= 144.0 + 1e-9));
    }

    #[test]
    fn the_beat_tempo_is_the_tempo_where_there_is_no_beat_to_trust() {
        let chart = ChartState {
            motion_octave: 1,
            ..Default::default()
        };
        let felt = MusicValues {
            feel: 7.0,
            ..Default::default()
        };
        let mut rig = Rig::default();
        let m = rig.hold(felt, Some(&chart), &Rhythm::default(), 3.0);
        assert_eq!((m.tempo, m.beat_tempo), (110.0, 110.0));
        // The beat becomes trusted: both glide, from what `feel` stood for, to their targets.
        let m = rig.step(raw_bpm(120.0), Some(&chart), &beating(120.0, 4.0));
        assert!(
            m.beat_tempo > 110.0 && m.beat_tempo < 120.0,
            "{}",
            m.beat_tempo
        );
        assert!(m.tempo > 110.0 && m.tempo < 130.0, "{}", m.tempo);
        let m = rig.hold(raw_bpm(120.0), Some(&chart), &beating(120.0, 4.0), 6.0);
        assert_eq!((m.tempo, m.beat_tempo), (240.0, 120.0));
        // And lost again: back to one.
        let m = rig.hold(felt, Some(&chart), &Rhythm::default(), 10.0);
        assert_eq!(m.tempo, m.beat_tempo);
        assert!((m.tempo - 110.0).abs() < 0.1, "{}", m.tempo);
    }

    #[test]
    fn the_beat_tempo_does_not_jump_when_the_beat_is_lost() {
        let chart = ChartState {
            motion_octave: 1,
            beats_per_bar: 4.0,
            ..Default::default()
        };
        let felt = MusicValues {
            feel: 5.0,
            ..Default::default()
        };
        let mut rig = Rig::default();
        let (mut beat, mut m) = (0.0, MusicValues::default());
        for _ in 0..200 {
            beat += DT * 2.0;
            m = rig.step(raw_bpm(120.0), Some(&chart), &beating(120.0, beat));
        }
        assert_eq!((m.tempo, m.beat_tempo), (240.0, 120.0));
        // Trust is lost: the beat's tempo glides from 120 to what `feel` says, a frame at a time.
        let mut last = m.beat_tempo;
        for _ in 0..200 {
            m = rig.step(felt, Some(&chart), &Rhythm::default());
            // A frame moves it by less than one just noticeable difference of tempo (the last
            // step of a glide, onto its target, included: [`TEMPO_JND`]).
            assert!(
                f64::from(m.beat_tempo - last).abs() <= TEMPO_JND * f64::from(last),
                "{last} to {}",
                m.beat_tempo
            );
            last = m.beat_tempo;
        }
        // Both glides are over: one tempo again.
        let want = tempo_from_feel(5.0) as f32;
        assert_eq!((m.tempo, m.beat_tempo), (want, want));
    }

    #[test]
    fn without_a_beat_the_tempo_comes_from_how_fast_the_music_feels() {
        assert_eq!(tempo_from_feel(0.0), 90.0);
        assert_eq!(tempo_from_feel(-1.0), 90.0);
        assert_eq!(tempo_from_feel(f64::NAN), 90.0);
        assert!((tempo_from_feel(3.0) - 70.0).abs() < 1e-12);
        assert!((tempo_from_feel(7.0) - 110.0).abs() < 1e-12);
        assert_eq!(tempo_from_feel(3.0) as f32, 70.0);
        assert_eq!(tempo_from_feel(7.0) as f32, 110.0);
        let lo = tempo_from_feel(1.0);
        let hi = tempo_from_feel(12.0);
        assert!(lo > 65.2 && lo < 70.0, "{lo}");
        assert!(hi > 110.0 && hi < 118.1, "{hi}");
        let mid = tempo_from_feel(5.0);
        assert!(mid > 70.0 && mid < 110.0, "{mid}");
        let mut last = 0.0;
        for k in 1..200 {
            let v = tempo_from_feel(f64::from(k) * 0.1);
            assert!(v > last && v > 65.2 && v < 118.1, "{k}: {v}");
            last = v;
        }
        let mut rig = Rig::default();
        let raw = MusicValues {
            feel: 7.0,
            ..Default::default()
        };
        assert_eq!(rig.step(raw, None, &Rhythm::default()).tempo, 110.0);
    }

    #[test]
    fn the_tempo_glides_to_a_new_target_and_then_follows_exactly() {
        let mut rig = Rig::default();
        let nothing = Rhythm::default();
        let felt = MusicValues {
            feel: 3.0,
            ..Default::default()
        };
        rig.hold(felt, None, &nothing, 1.0);
        // The beat becomes trusted: no jump to 150, a glide towards it.
        let m = rig.step(raw_bpm(150.0), None, &beating(150.0, 10.0));
        assert!(m.tempo > 70.0 && m.tempo < 75.0, "{}", m.tempo);
        let m = rig.hold(raw_bpm(150.0), None, &beating(150.0, 10.0), 1.0);
        assert!(m.tempo > 100.0 && m.tempo < 140.0, "{}", m.tempo);
        // Once within half a bpm the glide ends and it is exact.
        let m = rig.hold(raw_bpm(150.0), None, &beating(150.0, 10.0), 4.5);
        assert_eq!(m.tempo, 150.0);
        // A small change is told as it comes, a step glides.
        let m = rig.step(raw_bpm(150.4), None, &beating(150.4, 10.0));
        assert_eq!(m.tempo, 150.4);
        let m = rig.step(raw_bpm(100.0), None, &beating(100.0, 10.0));
        assert!(m.tempo > 145.0, "{}", m.tempo);
        // And back: the beat is lost and the tempo glides to what `feel` says.
        let m = rig.step(felt, None, &nothing);
        assert!(m.tempo > 140.0, "{}", m.tempo);
        let m = rig.hold(felt, None, &nothing, 8.0);
        assert!((m.tempo - 70.0).abs() < 0.1, "{}", m.tempo);
    }

    #[test]
    fn the_meter_is_the_charts_bars_rounded_and_four_otherwise() {
        let meter = |chart: Option<f64>| {
            let mut rig = Rig::default();
            let chart = chart.map(|beats_per_bar| ChartState {
                beats_per_bar,
                ..Default::default()
            });
            let raw = MusicValues {
                beats_per_bar: chart.as_ref().map_or(4.0, |c| c.beats_per_bar as f32),
                ..Default::default()
            };
            rig.step(raw, chart.as_ref(), &Rhythm::default()).meter
        };
        assert_eq!(meter(None), 4.0);
        assert_eq!(meter(Some(3.0)), 3.0);
        assert_eq!(meter(Some(3.4)), 3.0);
        assert_eq!(meter(Some(1.0)), 1.0);
        assert_eq!(meter(Some(12.0)), 7.0);
        assert_eq!(meter(Some(0.0)), 4.0);
        assert_eq!(meter(Some(f64::NAN)), 4.0);
    }

    #[test]
    fn the_clock_never_goes_backwards() {
        let mut rig = Rig::default();
        let mut before = 0.0;
        let mut beat = 5.3;
        for i in 0..400 {
            // Trusted and untrusted by turns, the tracker's beat jumping about, and seeks.
            let trusted = (i / 37) % 2 == 0;
            beat += if i % 53 == 0 { -7.4 } else { DT * 2.0 };
            let rhythm = if trusted {
                beating(120.0, beat.max(0.0))
            } else {
                Rhythm::default()
            };
            let time = if i % 71 == 0 {
                300.0 - f64::from(i)
            } else {
                rig.time + DT
            };
            let m = rig.jump(raw_bpm(120.0), None, &rhythm, time);
            assert!(m.clock >= before, "frame {i}: {} < {before}", m.clock);
            before = m.clock;
        }
        assert!(before > 0.0);
    }

    #[test]
    fn without_a_beat_the_clock_steps_on_hits_and_rests_between_them() {
        let mut rig = Rig::default();
        let nothing = Rhythm::default();
        let felt = MusicValues {
            feel: 5.0,
            ..Default::default()
        };
        // No hits: it makes up no tempo.
        let m = rig.hold(felt, None, &nothing, 3.0);
        assert_eq!(m.clock, 0.0);
        // A hit: it eases on to the next whole beat and rests there.
        let hit = MusicValues { hits: 1, ..felt };
        let m = rig.step(hit, None, &nothing);
        assert!(m.clock > 0.0 && m.clock < 1.0, "{}", m.clock);
        let m = rig.hold(felt, None, &nothing, 1.0);
        assert_eq!(m.clock, 1.0);
        // Two hits in one frame are two steps.
        rig.step(MusicValues { hits: 2, ..felt }, None, &nothing);
        let m = rig.hold(felt, None, &nothing, 1.0);
        assert_eq!(m.clock, 3.0);
    }

    #[test]
    fn the_clock_steps_from_where_the_beat_left_it() {
        let mut rig = Rig::default();
        let m = rig.step(raw_bpm(120.0), None, &beating(120.0, 5.3));
        assert!((m.clock.fract() - 0.3).abs() < 1e-3, "{}", m.clock);
        // The beat is lost mid-beat: the clock waits there, and a hit takes it to the next one.
        let nothing = Rhythm::default();
        let held = rig.hold(MusicValues::default(), None, &nothing, 1.0);
        assert!(
            (held.clock - m.clock).abs() < 0.05,
            "{} {}",
            held.clock,
            m.clock
        );
        rig.step(
            MusicValues {
                hits: 1,
                ..Default::default()
            },
            None,
            &nothing,
        );
        let m = rig.hold(MusicValues::default(), None, &nothing, 1.0);
        assert_eq!(m.clock, held.clock.floor() + 1.0);
    }

    #[test]
    fn flow_moves_with_how_much_is_going_on() {
        let flow = |level: f32| {
            let mut rig = Rig::default();
            let raw = MusicValues {
                bass: level,
                mids: level,
                treble: level,
                feel: 5.0,
                ..Default::default()
            };
            rig.hold(raw, None, &Rhythm::default(), 10.0).flow
        };
        // At the average level it moves at `tempo_from_feel(5.0)`, louder faster, and in silence
        // not at all.
        let want = (tempo_from_feel(5.0) / 60.0 * 10.0) as f32;
        let average = flow(1.0);
        assert!((average - want).abs() < 0.3, "{average} vs {want}");
        assert!((flow(2.0) - 2.0 * average).abs() < 0.5);
        assert_eq!(flow(0.0), 0.0);
        assert!((flow(9.0) - 3.0 * average).abs() < 0.5);
    }

    #[test]
    fn feel_sway_handles_extreme_ratios_and_silent_audibility() {
        assert_eq!(feel_sway(1e308, 1e-308, 1.0, 0.0), 1.0);
        let hi = feel_sway(1e308, 1.0, 1e-308, 1.0);
        let lo = feel_sway(1e-308, 1.0, 1e308, 1.0);
        assert!(hi.is_finite() && (1.0 / FEEL_SWAY..=FEEL_SWAY).contains(&hi));
        assert!(lo.is_finite() && (1.0 / FEEL_SWAY..=FEEL_SWAY).contains(&lo));
        assert!(feel_sway(1e308, 1e-308, 1e-308, f64::NAN).is_finite());
        assert_eq!(feel_sway(6.0, 3.0, 2.0, 0.0), 1.0);
        assert_eq!(feel_sway(6.0, 3.0, 2.0, -5.0), 1.0);
    }

    #[test]
    fn section_feel_sway_bounds_ratios_and_handles_invalid_inputs() {
        for bad in [0.0, -2.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(section_feel_sway(bad, 4.0, 1.0), 1.0, "section {bad}");
            assert_eq!(section_feel_sway(4.0, bad, 1.0), 1.0, "song {bad}");
        }
        // Within one TEMPO_JND (4 %) of equal.
        assert_eq!(section_feel_sway(4.0 * 1.03, 4.0, 1.0), 1.0);
        assert_eq!(section_feel_sway(4.0 / 1.03, 4.0, 1.0), 1.0);
        // Zero or negative audibility silences sway; non-finite audibility falls back to 1.0.
        assert_eq!(section_feel_sway(7.0, 4.0, 0.0), 1.0);
        assert_eq!(section_feel_sway(7.0, 4.0, -1.0), 1.0);
        for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                section_feel_sway(7.0, 4.0, non_finite),
                section_feel_sway(7.0, 4.0, 1.0)
            );
        }
        // Moderate ratios sit strictly inside (1 / FEEL_SWAY, FEEL_SWAY).
        let fast = section_feel_sway(7.0, 4.0, 1.0);
        let slow = section_feel_sway(2.5, 4.0, 1.0);
        assert!(fast > 1.0 && fast < FEEL_SWAY, "{fast}");
        assert!(slow < 1.0 && slow > 1.0 / FEEL_SWAY, "{slow}");
        // Extreme finite ratios saturate finitely inside [1 / FEEL_SWAY, FEEL_SWAY].
        let hi = section_feel_sway(1e308, 1e-308, 1.0);
        let lo = section_feel_sway(1e-308, 1e308, 1.0);
        assert!(
            hi.is_finite() && (1.0 / FEEL_SWAY..=FEEL_SWAY).contains(&hi),
            "{hi}"
        );
        assert!(
            lo.is_finite() && (1.0 / FEEL_SWAY..=FEEL_SWAY).contains(&lo),
            "{lo}"
        );
    }

    #[test]
    fn feel_sway_is_hierarchical_and_monotone_across_a_smoothed_boundary() {
        // Inter-section contrast moves tempo even when `feel == section_feel`.
        assert!(feel_sway(4.5, 4.5, 3.0, 1.0) > 1.0);
        assert!(feel_sway(2.0, 2.0, 3.0, 1.0) < 1.0);
        // Zero-section chart matches a single-section chart.
        assert_eq!(feel_sway(5.0, 0.0, 3.0, 0.9), feel_sway(5.0, 3.0, 3.0, 0.9));
        // As `feel` and `section_feel_smooth` both rise smoothly across a boundary, sway stays
        // monotone (no snap/whiplash).
        let mut last = 0.0;
        for k in 0..=100 {
            let u = f64::from(k) / 100.0;
            let smoothstep = u * u * (3.0 - 2.0 * u);
            let f_sec = (3.0_f64.ln() + (5.0_f64.ln() - 3.0_f64.ln()) * smoothstep).exp();
            let feel = 3.0 + 2.0 * u;
            let s = feel_sway(feel, f_sec, 4.0, 1.0);
            assert!(s >= last - 1e-12, "{k}: {last} -> {s}");
            last = s;
        }
    }

    #[test]
    fn level_b_anchors_beatless_tempo_to_song_feel_and_resets_sway() {
        let chart = ChartState {
            feel: 6.0,
            section_feel: 5.0,
            section_feel_smooth: 5.0,
            song_feel: 4.0,
            audible_smooth: Some(1.0),
            ..Default::default()
        };
        let raw = MusicValues {
            feel: 6.0,
            ..Default::default()
        };
        let mut rig = Rig::default();
        let m = rig.hold(raw, Some(&chart), &Rhythm::default(), 6.0);
        let want = (tempo_from_feel(4.0) * feel_sway(6.0, 5.0, 4.0, 1.0)) as f32;
        assert_eq!(m.tempo, m.beat_tempo);
        assert!((m.tempo - want).abs() < 0.05, "{} vs {want}", m.tempo);
        assert!((54.3..=141.7).contains(&f64::from(m.tempo)));
        assert!((rig.signals.sway - 1.0).abs() < 1e-2);
    }

    #[test]
    fn chart_at_feeds_smoothed_feel_and_audibility_into_signals() {
        use crate::chart::Chart;
        let mut json: serde_json::Value =
            serde_json::from_str(&crate::scene::fixtures::chart_json(&[
                (0.0, 30.0, 0.5),
                (30.0, 60.0, 0.5),
            ]))
            .unwrap();
        json["version"] = 3.into();
        json["tempo"]["feel"] = 4.2.into();
        json["section_loudness_lu"] = serde_json::json!([0.0, 0.0]);
        json["loudness_p10"] = 0.5.into();
        json["silent_spans"] = serde_json::json!([]);
        let feel: Vec<f64> = (0..=120)
            .map(|k| if (k as f64 * 0.5) < 30.0 { 3.0 } else { 6.0 })
            .collect();
        let loudness: Vec<f64> = (0..=120)
            .map(|k| if (k as f64 * 0.5) < 30.0 { 0.0 } else { 1.0 })
            .collect();
        json["curves"]["hop"] = 0.5.into();
        json["curves"]["feel"] = feel.into();
        json["curves"]["loudness"] = loudness.into();
        let chart = Chart::from_analysis(serde_json::from_value(json).unwrap());

        let st = chart.at(30.0);
        assert_eq!(st.section_feel, 6.0);
        assert!(
            (st.section_feel_smooth - (3.0_f64 * 6.0).sqrt()).abs() < 1e-9,
            "{}",
            st.section_feel_smooth
        );
        let aud = st.audible_smooth.expect("audible_smooth should be Some");
        assert!(aud > 0.0 && aud < 1.0, "{aud}");

        let mut rig = Rig::default();
        let raw = MusicValues {
            bpm: st.bpm as f32,
            beat: st.beat as f32,
            feel: st.feel as f32,
            bass: 1.0,
            mids: 1.0,
            treble: 1.0,
            ..Default::default()
        };
        let m = rig.step(raw, Some(&st), &beating(st.bpm, st.beat));
        let want = (st.bpm * feel_sway(st.feel, st.section_feel_smooth, st.song_feel, aud)) as f32;
        let unsmoothed_sec =
            (st.bpm * feel_sway(st.feel, st.section_feel, st.song_feel, aud)) as f32;
        let unsmoothed_aud =
            (st.bpm * feel_sway(st.feel, st.section_feel_smooth, st.song_feel, 1.0)) as f32;
        assert!(
            (m.tempo - want).abs() < 1e-4,
            "tempo {} != want {want}",
            m.tempo
        );
        assert!(
            (m.tempo - unsmoothed_sec).abs() > 1.0,
            "tempo {} too close to unsmoothed section_feel {unsmoothed_sec}",
            m.tempo
        );
        assert!(
            (m.tempo - unsmoothed_aud).abs() > 1.0,
            "tempo {} too close to audible=1.0 fallback {unsmoothed_aud}",
            m.tempo
        );
    }

    #[test]
    fn the_clock_has_the_phase_of_the_beat_and_a_downbeat_at_a_multiple_of_the_meter() {
        let mut rig = Rig::default();
        // Free-running for a while, then a beat to trust, 37.3 beats counted so far.
        let felt = MusicValues {
            feel: 5.0,
            ..Default::default()
        };
        let free = rig.hold(felt, None, &Rhythm::default(), 3.2);
        let m = rig.step(raw_bpm(120.0), None, &beating(120.0, 37.3));
        assert!(m.clock >= free.clock);
        assert_eq!(m.clock.floor() as i64 % 4, 37 % 4);
        assert!((m.clock.fract() - 0.3).abs() < 1e-3, "{}", m.clock);
        // It does not move to the bar again, and keeps the phase as the beat goes on.
        let mut beat = 37.3;
        for _ in 0..100 {
            beat += 0.0877;
            let m = rig.step(raw_bpm(120.0), None, &beating(120.0, beat));
            assert_eq!(m.clock.floor() as i64 % 4, beat.floor() as i64 % 4);
            let apart = (m.clock.fract() - beat.fract() as f32).abs();
            assert!(apart.min(1.0 - apart) < 1e-3, "{apart}");
        }
    }

    #[test]
    fn the_downbeat_alignment_uses_the_charts_meter() {
        let mut rig = Rig::default();
        let chart = ChartState {
            beats_per_bar: 3.0,
            ..sectioned()
        };
        let raw = MusicValues {
            bpm: 120.0,
            beats_per_bar: 3.0,
            ..Default::default()
        };
        let m = rig.step(raw, Some(&chart), &beating(120.0, 11.5));
        assert_eq!(m.meter, 3.0);
        assert_eq!(m.clock.floor() as i64 % 3, 11 % 3);
    }

    #[test]
    fn the_meter_of_a_chart_is_its_bar_in_quarter_notes_and_the_clock_keeps_the_beats_whole_number()
    {
        let meter = |bar_quarters: f64, beats_per_bar: f64, beat: f64| {
            let mut rig = Rig::default();
            let chart = ChartState {
                beats_per_bar,
                bar_quarters,
                ..sectioned()
            };
            let raw = MusicValues {
                bpm: 120.0,
                beats_per_bar: beats_per_bar as f32,
                ..Default::default()
            };
            rig.step(raw, Some(&chart), &beating(120.0, beat))
        };
        // 7/8: 3.5 quarter notes to the bar; the clock is the beat's own, whole and phase.
        let m = meter(3.5, 7.0, 11.25);
        assert_eq!((m.meter, m.clock), (3.5, 11.25));
        // 9/8 is 4.5, 12/8 is 6 (a whole number, where the bar is aligned as before).
        assert_eq!(meter(4.5, 3.0, 20.5).meter, 4.5);
        let m = meter(6.0, 4.0, 13.5);
        assert_eq!(m.meter, 6.0);
        assert_eq!(m.clock.floor() as i64 % 6, 13 % 6);
        // Everything of a bar that counts seconds takes quarter notes: the bar of 7/8 at 120 a
        // minute is 1.75 s, and `drive` starts to ramp 4 bars (7 s) before a section's end.
        let ramp = |left: f32| {
            let mut rig = Rig::default();
            let chart = ChartState {
                beats_per_bar: 7.0,
                bar_quarters: 3.5,
                section_left: f64::from(left),
                ..sectioned()
            };
            let raw = MusicValues {
                bpm: 120.0,
                beats_per_bar: 7.0,
                section_energy: 0.0,
                next_energy: 1.0,
                section_left: left,
                ..Default::default()
            };
            rig.hold(raw, Some(&chart), &beating(120.0, 5.0), 20.0)
                .drive
        };
        // 8 s left is out of the ramp; 3.5 s left is half way in (squared, a quarter).
        assert!(ramp(8.0) < 0.01, "{}", ramp(8.0));
        assert!((ramp(3.5) - 0.25).abs() < 0.02, "{}", ramp(3.5));
    }

    #[test]
    fn a_seek_or_the_chart_arriving_moves_the_clock_to_the_bar_again() {
        let mut rig = Rig::default();
        let mut beat = 8.0;
        for _ in 0..40 {
            beat += DT * 2.0;
            rig.step(raw_bpm(120.0), None, &beating(120.0, beat));
        }
        // The chart arrives, counting its beats from somewhere else: 101.5, the second beat of
        // its bar of 4.
        let chart = sectioned();
        let raw = MusicValues {
            beats_per_bar: 4.0,
            ..raw_bpm(120.0)
        };
        let before = rig.signals.clock;
        let m = rig.step(raw, Some(&chart), &beating(120.0, 101.5));
        assert!(f64::from(m.clock) >= before);
        assert_eq!(m.clock.floor() as i64 % 4, 101 % 4);
        // A seek: the beat now counts 202.25.
        let m = rig.jump(raw, Some(&chart), &beating(120.0, 202.25), 100.0);
        assert_eq!(m.clock.floor() as i64 % 4, 202 % 4);
        assert!((m.clock.fract() - 0.25).abs() < 1e-3, "{}", m.clock);
    }

    #[test]
    fn locked_falls_to_zero_after_one_and_a_half_beats_without_one() {
        assert_eq!(LOCK_BEATS, 1.5);
        let mut rig = Rig::default();
        let rhythm = beating(120.0, 4.0);
        // A beat every 0.5 s for four seconds.
        let mut m = MusicValues::default();
        for i in 0..80 {
            let raw = MusicValues {
                beats: u32::from(i % 10 == 0),
                ..raw_bpm(120.0)
            };
            m = rig.step(raw, None, &rhythm);
        }
        assert!(m.locked > 0.95, "{}", m.locked);
        // 1.5 beats at 120 bpm are 0.75 s (`LOCK_BEATS`): still locked a quarter of a second after
        // the last beat, gone well after.
        let m = rig.hold(raw_bpm(120.0), None, &rhythm, 0.1);
        assert!(m.locked > 0.9, "{}", m.locked);
        let m = rig.hold(raw_bpm(120.0), None, &rhythm, 3.0);
        assert!(m.locked < 0.02, "{}", m.locked);
        // And an untrusted tracker is never locked.
        let mut rig = Rig::default();
        let m = rig.hold(
            MusicValues {
                beats: 1,
                ..Default::default()
            },
            None,
            &Rhythm::default(),
            2.0,
        );
        assert_eq!(m.locked, 0.0);
    }

    #[test]
    fn drive_ramps_towards_the_next_sections_energy_at_the_end_of_a_section() {
        let chart = sectioned();
        let section = |left: f32, bpm: f32| MusicValues {
            section_energy: 0.2,
            next_energy: 0.9,
            section_left: left,
            bpm,
            beats_per_bar: 4.0,
            ..Default::default()
        };
        let mut rig = Rig::default();
        let beating = beating(60.0, 1.0);
        // Far from the end: the section's own energy.
        let m = rig.hold(section(60.0, 60.0), Some(&chart), &beating, 3.0);
        assert!((m.drive - 0.2).abs() < 1e-3, "{}", m.drive);
        // 4 bars of 4 beats at 60 bpm are 16 s: 4 s left is 3/4 of the way, squared.
        let m = rig.hold(section(4.0, 60.0), Some(&chart), &beating, 3.0);
        assert!((m.drive - (0.2 + 0.7 * 0.5625)).abs() < 1e-3, "{}", m.drive);
        let m = rig.hold(section(0.0, 60.0), Some(&chart), &beating, 3.0);
        assert!((m.drive - 0.9).abs() < 1e-3, "{}", m.drive);
        // With no beat to trust the ramp is 8 s: 4 s left is halfway, squared.
        let mut rig = Rig::default();
        let nothing = Rhythm::default();
        let m = rig.hold(section(4.0, 0.0), Some(&chart), &nothing, 3.0);
        assert!((m.drive - (0.2 + 0.7 * 0.25)).abs() < 1e-3, "{}", m.drive);
    }

    #[test]
    fn without_a_chart_drive_follows_the_loudness_slowly_and_intensity_the_energy() {
        let mut rig = Rig::default();
        let raw = MusicValues {
            loudness: 0.6,
            energy: 1.4,
            ..Default::default()
        };
        let nothing = Rhythm::default();
        let m = rig.step(raw, None, &nothing);
        assert!((m.drive - 0.6).abs() < 1e-6);
        let loud = MusicValues {
            loudness: 1.0,
            ..raw
        };
        // The step from 0.6 to 1 is not made in a frame, but is in ten seconds.
        let m = rig.step(loud, None, &nothing);
        assert!(m.drive > 0.6 && m.drive < 0.62, "{}", m.drive);
        let m = rig.hold(loud, None, &nothing, 10.0);
        assert!(m.drive > 0.99, "{}", m.drive);
        assert!((m.intensity - 0.8).abs() < 1e-3, "{}", m.intensity);
        // With a chart, intensity is its loudness.
        let mut rig = Rig::default();
        let chart = sectioned();
        let m = rig.hold(
            MusicValues {
                loudness: 0.3,
                energy: 1.9,
                ..Default::default()
            },
            Some(&chart),
            &nothing,
            5.0,
        );
        assert!((m.intensity - 0.3).abs() < 1e-3, "{}", m.intensity);
    }

    /// A frame at a section line, with the sections' energy now `energy`.
    fn section_line(energy: f32) -> MusicValues {
        MusicValues {
            sections: 1,
            section_energy: energy,
            beats_per_bar: 4.0,
            ..Default::default()
        }
    }

    #[test]
    fn a_section_that_lifts_the_energy_is_a_full_cue_and_a_flat_one_half() {
        let chart = sectioned();
        let nothing = Rhythm::default();
        let level = |energy| MusicValues {
            section_energy: energy,
            ..Default::default()
        };
        let mut rig = Rig::default();
        rig.hold(level(0.3), Some(&chart), &nothing, 1.0);
        let m = rig.step(section_line(0.6), Some(&chart), &nothing);
        assert_eq!((m.cues, m.cue), (1, 1.0));
        // The envelope fades with a time constant of a second.
        let m = rig.hold(level(0.6), Some(&chart), &nothing, 1.0);
        assert!((m.cue - (-1.0f32).exp()).abs() < 0.01, "{}", m.cue);
        // Two cues are not closer than 4 s: this flat section comes a second after, and is dropped.
        let m = rig.step(section_line(0.62), Some(&chart), &nothing);
        assert_eq!(m.cues, 0);
        rig.hold(level(0.62), Some(&chart), &nothing, 4.0);
        let m = rig.step(section_line(0.64), Some(&chart), &nothing);
        assert_eq!((m.cues, m.cue), (1, 0.5));
        assert_eq!(m.cue_in, 0.0);
    }

    #[test]
    fn without_a_chart_every_eighth_bar_of_a_steady_beat_is_a_small_cue() {
        let mut rig = Rig::default();
        let rhythm = beating(120.0, 4.0);
        for i in 0..60 {
            let raw = MusicValues {
                beats: u32::from(i % 10 == 0),
                ..raw_bpm(120.0)
            };
            let m = rig.step(raw, None, &rhythm);
            assert_eq!((m.cues, m.cue_in), (0, -1.0));
        }
        let bar = MusicValues {
            bars: 1,
            beats: 1,
            ..raw_bpm(120.0)
        };
        // A bar line every half second or so, 16 of them.
        let mut cues = Vec::new();
        let mut cue = 0.0;
        for _ in 0..16 {
            let m = rig.step(bar, None, &rhythm);
            cues.push(m.cues);
            if m.cues > 0 {
                cue = m.cue;
            }
            rig.hold(raw_bpm(120.0), None, &rhythm, 0.5);
        }
        // The eighth and the sixteenth bar, 4.4 s apart.
        assert_eq!(cues.iter().sum::<u32>(), 2);
        assert_eq!((cues[7], cues[15]), (1, 1));
        assert_eq!(cue, 0.3);
    }

    #[test]
    fn a_chart_with_one_long_section_still_cues_every_eighth_bar_and_a_section_resets_the_count() {
        let chart = sectioned();
        let rhythm = beating(120.0, 4.0);
        let mut rig = Rig::default();
        let beat = MusicValues {
            beats: 1,
            ..raw_bpm(120.0)
        };
        for _ in 0..40 {
            rig.step(beat, Some(&chart), &rhythm);
            rig.hold(raw_bpm(120.0), Some(&chart), &rhythm, 0.45);
        }
        let bar = MusicValues { bars: 1, ..beat };
        let mut cues = Vec::new();
        for _ in 0..8 {
            cues.push(rig.step(bar, Some(&chart), &rhythm).cues);
            rig.hold(raw_bpm(120.0), Some(&chart), &rhythm, 0.5);
        }
        assert_eq!(cues, [0, 0, 0, 0, 0, 0, 0, 1]);
        // Five bars, a section start (a cue of its own, 4 s on), then seven more bars: none yet,
        // the eighth since the section is a cue.
        for _ in 0..5 {
            rig.step(bar, Some(&chart), &rhythm);
            rig.hold(raw_bpm(120.0), Some(&chart), &rhythm, 0.9);
        }
        let line = MusicValues {
            sections: 1,
            section_energy: 0.5,
            ..bar
        };
        assert_eq!(rig.step(line, Some(&chart), &rhythm).cues, 1);
        let mut cues = Vec::new();
        for _ in 0..8 {
            rig.hold(raw_bpm(120.0), Some(&chart), &rhythm, 0.5);
            cues.push(rig.step(bar, Some(&chart), &rhythm).cues);
        }
        assert_eq!(cues, [0, 0, 0, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn without_a_beat_or_a_chart_a_hit_after_a_long_quiet_is_a_faint_cue() {
        let mut rig = Rig::default();
        let nothing = Rhythm::default();
        let hit = MusicValues {
            hits: 1,
            ..Default::default()
        };
        rig.step(MusicValues::default(), None, &nothing);
        let m = rig.step(hit, None, &nothing);
        assert_eq!((m.cues, m.cue), (1, 0.2));
        // Hits go on, and none is a cue for 16 s.
        for _ in 0..300 {
            assert_eq!(rig.step(hit, None, &nothing).cues, 0);
        }
        rig.hold(MusicValues::default(), None, &nothing, 2.0);
        assert_eq!(rig.step(hit, None, &nothing).cues, 1);
    }

    #[test]
    fn a_seek_or_the_chart_arriving_is_no_cue() {
        let chart = sectioned();
        let nothing = Rhythm::default();
        let mut rig = Rig::default();
        rig.step(MusicValues::default(), None, &nothing);
        // The chart arrives on a frame that also counts a section.
        let m = rig.step(section_line(0.9), Some(&chart), &nothing);
        assert_eq!(m.cues, 0);
        // The very first frame of all.
        let mut rig = Rig::default();
        assert_eq!(rig.step(section_line(0.9), Some(&chart), &nothing).cues, 0);
        // A seek.
        rig.hold(MusicValues::default(), Some(&chart), &nothing, 1.0);
        let m = rig.jump(section_line(0.9), Some(&chart), &nothing, 120.0);
        assert_eq!(m.cues, 0);
    }

    fn with_harmonic(count: usize, time: f64, strength: f64) -> ChartState {
        let mut chart = sectioned();
        chart.latest[3] = LatestOnset {
            count,
            time,
            strength,
        };
        chart
    }

    #[test]
    fn the_charts_harmonic_onsets_are_notes() {
        let mut rig = Rig::default();
        let nothing = Rhythm::default();
        let raw = MusicValues::default();
        rig.step(raw, Some(&with_harmonic(0, 0.0, 0.0)), &nothing);
        let t = rig.time;
        let m = rig.step(raw, Some(&with_harmonic(1, t, 0.7)), &nothing);
        assert_eq!(m.notes, 1);
        assert!((m.note - 0.7).abs() < 1e-6);
        // The same onset is not new on the next frame, and the envelope fades.
        let m = rig.step(raw, Some(&with_harmonic(1, t, 0.7)), &nothing);
        assert_eq!(m.notes, 0);
        assert!(m.note < 0.7);
        // A weak one is an ornament; one 0.05 s after the last is too close.
        let t = rig.time;
        assert_eq!(
            rig.step(raw, Some(&with_harmonic(2, t, 0.1)), &nothing)
                .notes,
            0
        );
        assert_eq!(
            rig.step(raw, Some(&with_harmonic(3, t - 0.05, 0.9)), &nothing)
                .notes,
            0
        );
        let t = rig.time;
        assert_eq!(
            rig.step(raw, Some(&with_harmonic(4, t, 0.9)), &nothing)
                .notes,
            1
        );
        // A seek over onsets and the next frame's onset: only the latter.
        let m = rig.jump(raw, Some(&with_harmonic(9, 80.0, 0.9)), &nothing, 80.0);
        assert_eq!(m.notes, 0);
        let m = rig.step(raw, Some(&with_harmonic(10, 80.2, 0.9)), &nothing);
        assert_eq!(m.notes, 1);
    }

    #[test]
    fn without_a_chart_a_rise_of_the_mids_is_a_note_that_needs_to_arm_again() {
        let mut rig = Rig::default();
        let nothing = Rhythm::default();
        let mids = |mids| MusicValues {
            mids,
            ..Default::default()
        };
        rig.hold(mids(1.0), None, &nothing, 2.0);
        let m = rig.step(mids(1.6), None, &nothing);
        assert_eq!(m.notes, 1);
        // Strength is the rise over twice the threshold.
        assert!((m.note - 0.6 / 0.7).abs() < 0.05, "{}", m.note);
        // Held up it is no new note, though the average has not caught up for a while.
        for _ in 0..10 {
            assert_eq!(rig.step(mids(1.6), None, &nothing).notes, 0);
        }
        // Down (arming again) and up: a second note.
        rig.hold(mids(1.0), None, &nothing, 3.0);
        assert_eq!(rig.step(mids(1.5), None, &nothing).notes, 1);
        // A small rise is none.
        rig.hold(mids(1.0), None, &nothing, 3.0);
        assert_eq!(rig.step(mids(1.2), None, &nothing).notes, 0);
    }

    #[test]
    fn the_bands_rise_fast_and_fall_slowly() {
        let mut rig = Rig::default();
        let nothing = Rhythm::default();
        let loud = MusicValues {
            bass: 1.0,
            ..Default::default()
        };
        rig.step(MusicValues::default(), None, &nothing);
        let m = rig.hold(loud, None, &nothing, 0.1);
        assert!(m.band_low > 0.9, "{}", m.band_low);
        assert_eq!((m.band_mid, m.band_high), (0.0, 0.0));
        let m = rig.hold(MusicValues::default(), None, &nothing, 0.1);
        assert!(m.band_low > 0.5 && m.band_low < 0.65, "{}", m.band_low);
    }

    #[test]
    fn a_hard_hit_in_a_loud_section_is_an_impact_and_two_are_six_seconds_apart() {
        let chart = sectioned();
        let nothing = Rhythm::default();
        let section = |low| MusicValues {
            section_energy: 0.8,
            next_energy: 0.8,
            section_left: 100.0,
            low,
            ..Default::default()
        };
        let mut rig = Rig::default();
        rig.hold(section(0.0), Some(&chart), &nothing, 1.0);
        let m = rig.step(section(1.0), Some(&chart), &nothing);
        assert_eq!((m.impacts, m.impact), (1, 1.0));
        // Held above the level, and a second hit 2 s later: not yet.
        assert_eq!(rig.step(section(1.0), Some(&chart), &nothing).impacts, 0);
        rig.hold(section(0.0), Some(&chart), &nothing, 2.0);
        assert_eq!(rig.step(section(1.0), Some(&chart), &nothing).impacts, 0);
        rig.hold(section(0.0), Some(&chart), &nothing, 6.0);
        assert_eq!(rig.step(section(0.97), Some(&chart), &nothing).impacts, 1);
        // Below the level: not a hit.
        rig.hold(section(0.0), Some(&chart), &nothing, 7.0);
        assert_eq!(rig.step(section(0.9), Some(&chart), &nothing).impacts, 0);
    }

    #[test]
    fn a_quiet_section_has_no_impacts_and_without_a_chart_the_kick_makes_them() {
        let chart = sectioned();
        let nothing = Rhythm::default();
        let quiet = |low| MusicValues {
            section_energy: 0.3,
            next_energy: 0.3,
            section_left: 100.0,
            low,
            ..Default::default()
        };
        let mut rig = Rig::default();
        rig.hold(quiet(0.0), Some(&chart), &nothing, 1.0);
        assert_eq!(rig.step(quiet(1.0), Some(&chart), &nothing).impacts, 0);
        // Live: loud (the drive follows the loudness) and a kick.
        let mut rig = Rig::default();
        let loud = MusicValues {
            loudness: 0.9,
            ..Default::default()
        };
        let kick = |kick| Rhythm {
            kick,
            ..Default::default()
        };
        rig.hold(loud, None, &kick(0.0), 1.0);
        let m = rig.step(loud, None, &kick(1.0));
        assert_eq!(m.impacts, 1);
        // A seek is not one.
        let mut rig = Rig::default();
        rig.hold(loud, None, &kick(0.0), 1.0);
        assert_eq!(rig.jump(loud, None, &kick(1.0), 500.0).impacts, 0);
    }

    // ---- dynamics and build ----

    /// A state of a chart whose loudness range is `lra` LU.
    fn ranged(lra: f64) -> ChartState {
        ChartState { lra, ..sectioned() }
    }

    #[test]
    fn without_a_chart_or_a_measured_range_dynamics_is_one_half() {
        let nothing = Rhythm::default();
        let mut rig = Rig::default();
        assert_eq!(
            rig.step(MusicValues::default(), None, &nothing).dynamics,
            0.5
        );
        // A chart of version 1 reads `lra` 0, so does one of silence.
        let mut rig = Rig::default();
        let m = rig.hold(MusicValues::default(), Some(&ranged(0.0)), &nothing, 2.0);
        assert_eq!(m.dynamics, 0.5);
        assert_eq!(DYNAMICS_UNKNOWN, 0.5);
    }

    #[test]
    fn dynamics_rises_with_the_range_and_stays_inside_0_1() {
        let nothing = Rhythm::default();
        let dynamics = |lra: f64| {
            Rig::default()
                .step(MusicValues::default(), Some(&ranged(lra)), &nothing)
                .dynamics
        };
        let mut last = 0.0f32;
        for lra in [
            0.01, 0.1, 0.5, 1.0, 2.0, 5.0, 5.57, 6.0, 10.0, 25.0, 60.0, 1.0e6,
        ] {
            let d = dynamics(lra);
            assert!(d > last && d < 1.0, "{lra}: {d} after {last}");
            last = d;
        }
        // A range of the dev median reads one half, as the unknown one does.
        assert!((dynamics(LRA_HALF) - 0.5).abs() < 1e-6);
        // Twice the median is two thirds.
        assert!((dynamics(2.0 * LRA_HALF) - 2.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn dynamics_glides_when_the_chart_arrives_and_is_steady_within_a_song() {
        let nothing = Rhythm::default();
        let mut rig = Rig::default();
        let raw = MusicValues::default();
        rig.hold(raw, None, &nothing, 1.0);
        let chart = ranged(15.0);
        let target = 15.0 / (15.0 + LRA_HALF);
        let mut before = 0.5f64;
        let step = 1.0 - (-DT / TEMPO_GLIDE).exp();
        for _ in 0..200 {
            let d = f64::from(rig.step(raw, Some(&chart), &nothing).dynamics);
            // Never further than a frame's share of what was left, never past the target.
            assert!(
                (d - before).abs() <= (target - before).abs() * step + 1e-6,
                "{d} {before}"
            );
            assert!(d >= before - 1e-6 && d <= target + 1e-6);
            before = d;
        }
        assert!((before - target).abs() < 1e-3, "{before} {target}");
        // Within the song it does not move, with a seek or without one.
        let settled = rig.hold(raw, Some(&chart), &nothing, 20.0).dynamics;
        let after_seek = rig.jump(raw, Some(&chart), &nothing, 300.0).dynamics;
        assert_eq!(settled, after_seek);
        let later = rig.hold(raw, Some(&chart), &nothing, 5.0).dynamics;
        assert_eq!(settled, later);
        // A song of another range glides to it, and the chart leaving brings it back to one half.
        let m = rig.hold(raw, None, &nothing, 20.0);
        assert!((m.dynamics - 0.5).abs() < 1e-3, "{}", m.dynamics);
    }

    #[test]
    fn build_is_the_charts_anticipation_and_0_without_a_chart() {
        let nothing = Rhythm::default();
        let mut rig = Rig::default();
        let mut chart = ChartState {
            anticipation: 0.625,
            ..sectioned()
        };
        assert_eq!(
            rig.step(MusicValues::default(), Some(&chart), &nothing)
                .build,
            0.625
        );
        chart.anticipation = 0.0;
        assert_eq!(
            rig.step(MusicValues::default(), Some(&chart), &nothing)
                .build,
            0.0
        );
        assert_eq!(rig.step(MusicValues::default(), None, &nothing).build, 0.0);
    }

    /// The signals of the chart `song`, played from the start at the step of a plan, as the scene
    /// on screen takes them: every frame's `MusicValues`. With `announce` off the chart's
    /// anticipation is taken out of each frame.
    fn play(chart: &crate::Chart, seconds: f64, announce: bool) -> Vec<MusicValues> {
        let mut events = EventCounter::default();
        let rhythm = Rhythm::default();
        let steps = (seconds / DT).round() as usize;
        (0..steps)
            .map(|i| {
                let t = i as f64 * DT;
                let mut state = chart.at(t);
                if !announce {
                    state.anticipation = 0.0;
                }
                let rhythm = crate::chart::trusted_rhythm(rhythm, Some(&state));
                music(
                    &rhythm,
                    Some(&state),
                    Levels::default(),
                    (t, true),
                    &mut events,
                    DT,
                )
            })
            .collect()
    }

    /// The song of `test_songs`, its sections lifting at 22.5 s and 67.5 s (energy 0.35, 0.75,
    /// 0.4, 0.95: hard entries into the second and the fourth).
    fn lifting() -> crate::Chart {
        crate::test_songs::drum_chart()
    }

    #[test]
    fn a_build_ramp_ends_on_the_frame_its_section_cue_fires() {
        let frames = play(&lifting(), 90.0, true);
        let ramps: Vec<usize> = (0..frames.len() - 1)
            .filter(|&i| frames[i].build > 0.0 && frames[i + 1].build == 0.0)
            .collect();
        assert_eq!(ramps.len(), 2, "two hard entries: {ramps:?}");
        let first_end = ramps[0];
        for end in ramps {
            // The curve is read between its frames, so the last frame of a ramp is already on its
            // way down to 0; the ramp rose to the section's confidence before it.
            let top = (end.saturating_sub(4)..=end)
                .map(|i| frames[i].build)
                .fold(0.0, f32::max);
            assert!(top > 0.5, "{top}");
            let cue = (end..frames.len()).find(|&i| frames[i].cues > 0).unwrap();
            assert!(cue - end <= 2, "ramp ends at {end}, cue at {cue}");
            assert_eq!(frames[cue].cue, 1.0);
        }
        // The ramp is as long as the window and rises only.
        let first = frames.iter().position(|m| m.build > 0.0).unwrap();
        assert!(
            ((first_end - first) as f64 * DT - 2.0).abs() < 0.2,
            "{first} {first_end}"
        );
        assert!(
            frames[first..first_end]
                .windows(2)
                .all(|w| w[1].build >= w[0].build - 1e-6)
        );
        assert!(frames.iter().all(|m| (0.0..=1.0).contains(&m.build)));
    }

    #[test]
    fn cues_do_not_change_with_the_anticipation() {
        let song = lifting();
        let with = play(&song, 90.0, true);
        let without = play(&song, 90.0, false);
        let cues = |frames: &[MusicValues]| -> Vec<(usize, u32, f32)> {
            frames
                .iter()
                .enumerate()
                .filter(|(_, m)| m.cues > 0)
                .map(|(i, m)| (i, m.cues, m.cue))
                .collect()
        };
        assert!(cues(&with).len() >= 3);
        assert_eq!(cues(&with), cues(&without));
        // And nothing but `build` differs between the two plays.
        for (a, b) in with.iter().zip(&without) {
            assert_eq!(
                MusicValues { build: 0.0, ..*a },
                MusicValues { build: 0.0, ..*b }
            );
        }
        assert!(without.iter().all(|m| m.build == 0.0));
    }

    #[test]
    fn music_fills_the_signals_in() {
        let mut events = EventCounter::default();
        let m = music(
            &Rhythm::default(),
            None,
            Levels::default(),
            (1.0, true),
            &mut events,
            0.0,
        );
        assert_eq!((m.tempo, m.meter, m.cue_in), (90.0, 4.0, -1.0));
        let rhythm = beating(128.0, 9.5);
        let m = music(
            &rhythm,
            None,
            Levels::default(),
            (1.1, true),
            &mut events,
            0.001,
        );
        assert!(m.tempo >= 90.0 && m.tempo < 128.0);
        assert!((m.clock.fract() - 0.5).abs() < 1e-3);
    }

    // ---- hits: the trusted beat where the song has drums, else its notes ----

    /// The hit times of a played chart, in seconds.
    fn hit_times(frames: &[MusicValues]) -> Vec<f64> {
        frames
            .iter()
            .enumerate()
            .flat_map(|(i, m)| std::iter::repeat_n(i as f64 * DT, m.hits as usize))
            .collect()
    }

    #[test]
    fn a_drummed_chart_hits_on_every_trusted_beat_as_before() {
        let rhythm = Rhythm::default();
        for local in [Some(1.0), None] {
            let state = ChartState {
                bpm: 120.0,
                drum_local: local,
                ..beatless(5, 1.0, 0.9)
            };
            let mut hits = HitCounter::default();
            for (i, beats) in [1u32, 0, 2, 1].into_iter().enumerate() {
                let t = 1.0 + i as f64 * DT;
                let (n, hit) = hits.tick(&HitInput {
                    beats,
                    trusted: true,
                    chart: Some(&state),
                    rhythm: &rhythm,
                    song_time: t,
                    wall_dt: DT,
                });
                assert_eq!(n, beats, "{local:?}");
                assert_eq!(hit == 1.0, beats > 0);
            }
        }
    }

    #[test]
    fn a_drumless_chart_with_a_beat_hits_on_the_lead_or_harmonic_onsets_not_the_grid() {
        let rhythm = Rhythm::default();
        let mut state = ChartState {
            bpm: 120.0,
            drum_local: Some(0.0),
            ..beatless(0, 0.0, 0.0)
        };
        let mut hits = HitCounter::default();
        let tick = |hits: &mut HitCounter, state: &ChartState, beats, t| {
            hits.tick(&HitInput {
                beats,
                trusted: true,
                chart: Some(state),
                rhythm: &rhythm,
                song_time: t,
                wall_dt: DT,
            })
        };
        tick(&mut hits, &state, 0, 1.0);
        // A beat on the grid with no new onset: no hit.
        assert_eq!(tick(&mut hits, &state, 1, 1.05).0, 0);
        // A new strong onset of the lead stream: one hit with its strength, with or without a beat.
        state.latest[0] = LatestOnset {
            count: 1,
            time: 1.4,
            strength: 0.8,
        };
        let (n, hit) = tick(&mut hits, &state, 1, 1.45);
        assert_eq!(n, 1);
        assert!((hit - 0.8).abs() < 0.01);
        // A weak onset is left out.
        state.latest[0] = LatestOnset {
            count: 2,
            time: 2.0,
            strength: 0.1,
        };
        assert_eq!(tick(&mut hits, &state, 1, 2.05).0, 0);
    }

    #[test]
    fn a_drum_entry_switches_to_beats_and_back_without_two_hits_within_the_gap() {
        let rhythm = Rhythm::default();
        let mut state = ChartState {
            bpm: 120.0,
            drum_local: Some(1.0),
            ..beatless(0, 0.0, 0.0)
        };
        let mut hits = HitCounter::default();
        let tick = |hits: &mut HitCounter, state: &ChartState, beats, t| {
            hits.tick(&HitInput {
                beats,
                trusted: true,
                chart: Some(state),
                rhythm: &rhythm,
                song_time: t,
                wall_dt: DT,
            })
            .0
        };
        let note = |state: &mut ChartState, count: usize, time: f64| {
            state.latest[0] = LatestOnset {
                count,
                time,
                strength: 0.9,
            };
        };
        tick(&mut hits, &state, 0, 1.0);
        // With drums here a beat is a hit.
        assert_eq!(tick(&mut hits, &state, 1, 1.05), 1);
        // The drums leave. A note 0.1 s after that beat hit is held back by the gap ...
        state.drum_local = Some(0.0);
        note(&mut state, 1, 1.15);
        assert_eq!(tick(&mut hits, &state, 0, 1.2), 0);
        // ... and one 0.3 s after it plays.
        note(&mut state, 2, 1.35);
        assert_eq!(tick(&mut hits, &state, 0, 1.4), 1);
        // The drums come back 0.1 s after that note: the beat on that frame is held back, and
        // the next one, past the gap, hits.
        state.drum_local = Some(1.0);
        assert_eq!(tick(&mut hits, &state, 1, 1.45), 0);
        assert_eq!(tick(&mut hits, &state, 0, 1.5), 0);
        assert_eq!(tick(&mut hits, &state, 1, 1.65), 1);
        // And the other way round: a beat hit, drums leave, a note 0.1 s later is held back.
        state.drum_local = Some(0.0);
        note(&mut state, 3, 1.7);
        assert_eq!(tick(&mut hits, &state, 0, 1.75), 0);
        // Every pair of hits in this run is at least HIT_GAP apart.
    }

    #[test]
    fn a_beat_60_ms_after_a_note_hit_is_held_back_and_a_pure_drum_song_is_untouched() {
        let rhythm = Rhythm::default();
        let mut state = ChartState {
            bpm: 120.0,
            drum_local: Some(0.0),
            ..beatless(0, 0.0, 0.0)
        };
        let tick = |hits: &mut HitCounter, state: &ChartState, beats, t| {
            hits.tick(&HitInput {
                beats,
                trusted: true,
                chart: Some(state),
                rhythm: &rhythm,
                song_time: t,
                wall_dt: DT,
            })
            .0
        };
        // Notes hit 0.06 s before a grid beat on a frame where the drums are back.
        let mut hits = HitCounter::default();
        tick(&mut hits, &state, 0, 1.0);
        state.latest[0] = LatestOnset {
            count: 1,
            time: 1.4,
            strength: 0.9,
        };
        assert_eq!(tick(&mut hits, &state, 0, 1.4), 1);
        state.drum_local = Some(1.0);
        assert_eq!(tick(&mut hits, &state, 1, 1.46), 0);
        // A song with drums all through never reaches the held-back path: every beat hits, even
        // 0.06 s after an onset hit of the same chart.
        let mut hits = HitCounter::default();
        state.drum_local = Some(1.0);
        tick(&mut hits, &state, 0, 1.0);
        for (i, t) in [1.4, 1.46, 1.52].into_iter().enumerate() {
            assert_eq!(tick(&mut hits, &state, 1, t), 1, "{i}");
        }
    }

    #[test]
    fn note_hits_never_come_more_than_four_a_second() {
        let rhythm = Rhythm::default();
        let mut state = ChartState {
            bpm: 120.0,
            drum_local: Some(0.0),
            ..beatless(0, 0.0, 0.0)
        };
        let mut hits = HitCounter::default();
        let mut times = Vec::new();
        // An onset on every frame (every 0.05 s), all strong.
        for i in 0..400usize {
            let t = 1.0 + i as f64 * DT;
            state.latest[0] = LatestOnset {
                count: i + 1,
                time: t,
                strength: 0.9,
            };
            let (n, _) = hits.tick(&HitInput {
                beats: u32::from(i % 10 == 0),
                trusted: true,
                chart: Some(&state),
                rhythm: &rhythm,
                song_time: t,
                wall_dt: DT,
            });
            times.extend(std::iter::repeat_n(t, n as usize));
        }
        assert!(times.len() > 40, "{}", times.len());
        for w in times.windows(5) {
            assert!(
                w[4] - w[0] >= 1.0 - 1e-9,
                "five hits within a second: {w:?}"
            );
        }
        assert!(times.windows(2).all(|w| w[1] - w[0] >= HIT_GAP - 1e-9));
    }

    #[test]
    fn the_clock_locked_beats_and_bars_do_not_change_when_hits_come_from_notes() {
        let drummed = play(&crate::test_songs::drum_chart(), 90.0, true);
        let drumless = play(&crate::test_songs::drumless_chart(), 90.0, true);
        assert_eq!(drummed.len(), drumless.len());
        for (a, b) in drummed.iter().zip(&drumless) {
            assert_eq!(
                (a.beats, a.bars, a.locked, a.clock, a.tempo, a.beat_tempo),
                (b.beats, b.bars, b.locked, b.clock, b.tempo, b.beat_tempo)
            );
        }
        assert!(drumless.iter().any(|m| m.locked > 0.5));
        // The drummed song hits on its grid, 2 a second; the piano piece on its notes (every
        // 0.75 s), and its first grid beat at 0.5 s is not one.
        let grid = hit_times(&drummed);
        let notes = hit_times(&drumless);
        assert!(grid.len() > 150, "{}", grid.len());
        assert!(!notes.is_empty() && notes.len() < grid.len());
        assert!(!drumless.iter().zip(&drummed).all(|(a, b)| a.hits == b.hits));
    }

    #[test]
    fn a_drum_entry_in_a_played_song_hits_on_its_beats_only_there() {
        let frames = play(&crate::test_songs::drum_entry_chart(), 60.0, true);
        let times = hit_times(&frames);
        let inside = times.iter().filter(|t| (31.0..39.0).contains(*t)).count();
        assert!(inside >= 14, "{inside}");
        // Two beats a second there, on the grid; outside it the notes (one every 0.75 s) hit,
        // fewer than the grid would.
        let before = times.iter().filter(|t| (10.0..20.0).contains(*t)).count();
        assert!((1..=14).contains(&before), "{before}");
    }

    #[test]
    fn cues_do_not_change_when_hits_come_from_notes() {
        let drummed = play(&crate::test_songs::drummed_twin_chart(), 90.0, true);
        let drumless = play(&crate::test_songs::drumless_chart(), 90.0, true);
        assert!(drummed.iter().zip(&drumless).any(|(a, b)| a.hits != b.hits));
        let cues = |frames: &[MusicValues]| -> Vec<(u32, u32)> {
            frames.iter().map(|m| (m.cues, m.cue.to_bits())).collect()
        };
        assert_eq!(cues(&drummed), cues(&drumless));
        assert!(drummed.iter().map(|m| m.cues).sum::<u32>() >= 3);
    }

    /// `HIT_MAX_FRAME`: a regression test of today's value. What it shows: song time moves by
    /// a frame, and by the length of a stall (the wall clock is not cut: `MAX_WALL_DT` only ends the fades); a seek moves it by 5 s or more. 2 s lies
    /// strictly between. Both ends, through `HitCounter::tick` and `Signals::tick`: a frame 2 s
    /// after the last still counts the new onset of the lead, and one 2.001 s after fires nothing
    /// (a seek or a stall).
    #[test]
    fn hit_max_frame_guard_bounds() {
        assert_eq!(HIT_MAX_FRAME, 2.0);
        let rhythm = Rhythm::default();
        let hits_after = |gap: f64| {
            let mut hits = HitCounter::default();
            let before = beatless(0, 0.0, 0.0);
            frame(&mut hits, Some(&before), &rhythm, 10.0);
            let onset = beatless(1, 10.0 + gap, 0.8);
            frame(&mut hits, Some(&onset), &rhythm, 10.0 + gap).0
        };
        assert_eq!(hits_after(0.5), 1);
        assert_eq!(hits_after(HIT_MAX_FRAME), 1, "HIT_MAX_FRAME 2.0");
        assert_eq!(hits_after(HIT_MAX_FRAME + 0.001), 0, "HIT_MAX_FRAME 2.001");
        assert_eq!(hits_after(-0.5), 0, "a seek back");
    }

    /// The ease of `clock` between two beats (`hermite_ease`) replaces the exponential approach and
    /// its snap at a distance of 0.002 beats: it ends on the beat, exactly, at rest, `2 CLOCK_STEP` after the
    /// hit, never goes back (whatever speed it had) and never passes the beat.
    #[test]
    fn the_clock_eases_to_the_beat_and_stops_there_without_an_arrival_distance() {
        let span = 2.0 * CLOCK_STEP;
        for speed in [0.0, 1.0, 5.0, 40.0, -3.0] {
            let mut last = 0.0;
            for i in 0..=100 {
                let (x, v) = hermite_ease(0.0, speed, 1.0, span * f64::from(i) / 100.0);
                assert!(
                    x >= last - 1e-12 && x <= 1.0 + 1e-12,
                    "{speed}: {x} after {last}"
                );
                assert!(v >= -1e-9, "{speed}: speed {v}");
                last = x;
            }
            assert_eq!(hermite_ease(0.0, speed, 1.0, span), (1.0, 0.0), "{speed}");
            assert_eq!(hermite_ease(0.0, speed, 1.0, 10.0), (1.0, 0.0), "{speed}");
        }
        // Through the signals: a hit puts the clock on the next whole beat within the ease, and a
        // hit in the middle of one carries on from where the clock is, as fast as it moves.
        let hit = MusicValues {
            hits: 1,
            ..Default::default()
        };
        let mut rig = Rig::default();
        let m = rig.step(MusicValues::default(), None, &Rhythm::default());
        assert_eq!(m.clock, 0.0);
        let mut last = 0.0;
        let m = rig.step(hit, None, &Rhythm::default());
        assert!(f64::from(m.clock) > last && m.clock < 1.0, "{}", m.clock);
        last = f64::from(m.clock);
        let m = rig.step(hit, None, &Rhythm::default());
        assert!(f64::from(m.clock) >= last, "{} after {last}", m.clock);
        let m = rig.hold(MusicValues::default(), None, &Rhythm::default(), 1.0);
        assert_eq!(m.clock, 2.0);
    }

    /// The live level is the share of the time heard below the energy, with the time heard recently
    /// counting more (`LEVEL_MEMORY`): the Fenwick history ranks as a sum over all levels does, a
    /// pause (no time heard) adds nothing, and the rescale at 500 e-folds leaves the rank as it was.
    #[test]
    fn the_level_history_is_a_time_weighted_empirical_distribution() {
        let mut history = LevelHistory::default();
        assert_eq!(history.hear(0.3, 0.0), 0.5);
        // Heard: 10 s at 0.2, then 10 s at 0.8 (the second counts more by e^(10/180)).
        history.hear(0.2, 10.0);
        history.hear(0.8, 10.0);
        let (old, new) = (
            10.0 * (10.0f64 / LEVEL_MEMORY).exp(),
            10.0 * (20.0f64 / LEVEL_MEMORY).exp(),
        );
        let total = old + new;
        let rank = history.hear(0.5, 0.0);
        assert!((rank - old / total).abs() < 1e-12, "{rank}");
        let rank = history.hear(0.8, 0.0);
        assert!((rank - (old + 0.5 * new) / total).abs() < 1e-12, "{rank}");
        // The same through all the levels: the prefix sums are the sums.
        let by_hand: f64 = history.weight[..LevelHistory::level(0.8)].iter().sum();
        assert!((history.below(LevelHistory::level(0.8)) - by_hand).abs() < 1e-9 * total);
        // The top of the range has a level of its own.
        assert_eq!(LevelHistory::level(1.0), LEVELS - 1);
        // Hours of music: the weights never overflow and the rank is what it was.
        let mut long = LevelHistory::default();
        let mut ranks = Vec::new();
        for i in 0..40_000 {
            let energy = if i % 2 == 0 { 0.25 } else { 0.75 };
            ranks.push(long.hear(energy, 5.0));
        }
        assert!(long.age / LEVEL_MEMORY <= LEVEL_RESCALE, "{}", long.age);
        assert!(long.total.is_finite() && long.total > 0.0);
        let (low, high) = (ranks[39_998], ranks[39_999]);
        assert!(low > 0.2 && low < 0.3, "{low}");
        assert!(high > 0.7 && high < 0.8, "{high}");
    }

    /// `TEMPO_JND` is one share of the tempo for both the step that starts a glide (once 2 bpm) and
    /// the distance that ends it (once 0.5 bpm): a step of the target of 3 % does not start a glide at 120 bpm,
    /// and one of 5 % does, a glide ends within 4 % of its target, and the share is the
    /// same at 60 and 240 bpm.
    #[test]
    fn the_tempo_glide_starts_and_ends_at_one_share_of_the_tempo() {
        assert_eq!(TEMPO_JND, 0.04);
        for base in [60.0, 120.0, 240.0] {
            let mut glide = TempoGlide::default();
            glide.follow(base, (true, true), true, true, 0.05, 0.05);
            glide.follow(base * 1.03, (true, true), true, false, 0.05, 0.05);
            assert_eq!(glide.glide, 0.0, "{base}");
            assert_eq!(glide.value, base * 1.03, "{base}");
            glide.follow(base * 1.03 * 1.05, (true, true), true, false, 0.05, 0.05);
            assert!(
                glide.glide > 0.0 && glide.value < base * 1.03 * 1.05,
                "{base}"
            );
            // Within a share of the target it is over.
            for _ in 0..200 {
                glide.follow(base * 1.03 * 1.05, (true, true), true, false, 0.05, 0.05);
            }
            assert_eq!(
                (glide.glide, glide.value),
                (0.0, base * 1.03 * 1.05),
                "{base}"
            );
        }
    }

    /// `LOCK_BEATS` counts the beats of the meter's grid, which are `bar_quarters / beats_per_bar`
    /// quarter notes long while `bpm` is in quarters: in 9/8 a beat is a dotted quarter and the lock
    /// edge is 1.5 of them (1.125 s at 120 bpm), not 1.5 quarters (which is one beat, with no room
    /// for a beat 0.05 s late). Beats 0.70 s and 0.80 s apart (a jitter of 50 ms) keep `locked`
    /// at 1, and 1.2 s without one lets it fall.
    #[test]
    fn locked_holds_in_a_compound_meter_through_a_jittering_beat() {
        let chart = ChartState {
            bar_quarters: 4.5,
            beats_per_bar: 3.0,
            ..Default::default()
        };
        let rhythm = beating(120.0, 4.0);
        let mut rig = Rig::default();
        let mut lowest: f32 = 1.0;
        for (i, gap) in (0..30)
            .map(|i| if i % 2 == 0 { 14 } else { 16 })
            .enumerate()
        {
            for frame in 0..gap {
                let raw = MusicValues {
                    beats: u32::from(frame == 0),
                    ..raw_bpm(120.0)
                };
                let m = rig.step(raw, Some(&chart), &rhythm);
                if i >= 10 {
                    lowest = lowest.min(m.locked);
                }
            }
        }
        assert!(lowest > 0.95, "locked dipped to {lowest}");
        let m = rig.hold(raw_bpm(120.0), Some(&chart), &rhythm, 1.2);
        assert!(m.locked < 0.2, "{}", m.locked);
        // In 4/4 the same 1.5 beats are 0.75 s: 1.5 s after the one beat it has fallen.
        let four = ChartState {
            bar_quarters: 4.0,
            beats_per_bar: 4.0,
            ..Default::default()
        };
        let mut rig = Rig::default();
        let _ = rig.step(
            MusicValues {
                beats: 1,
                ..raw_bpm(120.0)
            },
            Some(&four),
            &rhythm,
        );
        let m = rig.hold(raw_bpm(120.0), Some(&four), &rhythm, 1.5);
        assert!(m.locked < 0.2, "{}", m.locked);
    }

    /// The two clocks of a frame's wall time: the fades take `MAX_WALL_DT` of it and no more, so
    /// a frame of `MAX_WALL_DT` and one of ten times that leave every output the same to the bit;
    /// the timers take all of it, so a frame of half a minute lets a cooldown that a frame of
    /// 1 s does not.
    #[test]
    fn a_frame_longer_than_the_cap_fades_as_the_cap_and_counts_all_its_time() {
        let rhythm = Rhythm::default();
        let loud = MusicValues {
            loudness: 1.0,
            bass: 1.0,
            mids: 1.0,
            treble: 1.0,
            energy: 2.0,
            ..Default::default()
        };
        let run = |wall_dt: f64| {
            let mut signals = Signals::default();
            let frame = |signals: &mut Signals, wall_dt: f64, raw: MusicValues, t: f64| {
                let mut m = raw;
                signals.tick(
                    &SignalInput {
                        trusted: false,
                        chart: None,
                        rhythm: &rhythm,
                        song_time: t,
                        wall_dt,
                    },
                    &mut m,
                );
                m
            };
            frame(&mut signals, 0.05, loud, 0.0);
            frame(&mut signals, 0.05, loud, 0.05);
            let m = frame(&mut signals, wall_dt, MusicValues::default(), 0.1);
            (
                m.drive.to_bits(),
                m.intensity.to_bits(),
                m.band_low.to_bits(),
                m.impact.to_bits(),
                m.note.to_bits(),
                m.cue.to_bits(),
                m.locked.to_bits(),
                m.dynamics.to_bits(),
            )
        };
        assert_eq!(run(MAX_WALL_DT), run(10.0 * MAX_WALL_DT));
        assert_ne!(run(0.5), run(MAX_WALL_DT));
        // The cooldown of the idle cue is `CUE_IDLE` of wall time: one frame of 30 s is past it.
        let cues_after = |wall_dt: f64| {
            let mut signals = Signals::default();
            let hit = MusicValues {
                hits: 1,
                ..Default::default()
            };
            let mut out = Vec::new();
            for (i, dt) in [0.05, 0.05, 0.05, wall_dt].into_iter().enumerate() {
                let mut m = hit;
                signals.tick(
                    &SignalInput {
                        trusted: false,
                        chart: None,
                        rhythm: &rhythm,
                        song_time: 0.05 * i as f64,
                        wall_dt: dt,
                    },
                    &mut m,
                );
                out.push(m.cues);
            }
            out
        };
        assert_eq!(cues_after(1.0)[3], 0, "{:?}", cues_after(1.0));
        assert_eq!(cues_after(30.0)[3], 1, "{:?}", cues_after(30.0));
    }
}
