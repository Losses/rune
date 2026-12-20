//! The tunable numbers of the analysis, in one place, so that an evaluation can sweep them.
//! `Params::default()` is what the analysis has always used, bit for bit. Every field says what it
//! sets.
//!
//! [`Params::validate`] says whether a set can be used; the `*_with` entry points of the crate
//! call it.
//!
//! What is not here stays a `const` where it is used: the sample rate, the FFT sizes and hops
//! (see `front`), lengths of arrays, and everything else the shape of the data depends on.

use std::{f32::consts::LOG10_2, fmt};

use crate::front::{CFPS, FPS, N, SR};

/// A band of the spectrum an onset curve is made from: its edges (Hz) and the number of frames
/// the spectrum is compared back over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FluxBand {
    pub lo: f64,
    pub hi: f64,
    pub lag: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    // ---- front.rs
    /// Frames the harmonic median covers over time. Odd. Median-filter harmonic/percussive
    /// separation of Fitzgerald, "Harmonic/percussive separation using median filtering", DAFx-10
    /// (17 bins at FFT 4096, 44.1 kHz).
    pub median_size: usize,
    /// Bins the percussive median covers over frequency. Odd. See `median_size`.
    pub median_bins: usize,
    /// `log1p(compression * amplitude)` of the spectra.
    pub compression: f32,
    /// The lowest and highest frequency (Hz) whose bins vote for a pitch class in the chroma.
    pub chroma_range: (f64, f64),
    /// Compression of a bin's power before it votes for its pitch class.
    pub chroma_compression: f32,
    /// The lowest and highest frequency (Hz) of the timbre's log-spaced bands.
    pub timbre_range: (f64, f64),
    /// Keeps the log of an empty timbre band finite.
    pub timbre_floor: f32,
    /// Keeps the log of a silent frame's loudness finite.
    pub loud_floor: f32,
    /// The onset curves of the percussive part: low, mid and high.
    pub raw_low: FluxBand,
    pub raw_mid: FluxBand,
    pub raw_high: FluxBand,
    /// The harmonic part's note onsets.
    pub raw_harmonic: FluxBand,
    /// The three whole-spectrum bands, for the beat's onset strength.
    pub band_low: FluxBand,
    pub band_mid: FluxBand,
    pub band_high: FluxBand,
    /// The width (bins) of the maximum filter over the earlier frame in the onset curves.
    pub flux_max_size: usize,
    /// The frequencies (Hz) that split the percussive energy into low (below the first), mid
    /// (from the first to the second) and high (from the third).
    pub energy_low_end: f64,
    pub energy_mid_end: f64,
    pub energy_high_start: f64,

    // ---- back.rs
    /// The width (frames) of the Gaussian that smooths each raw onset curve.
    pub odf_sigma: f64,
    /// The percentile of a curve that reads 1.
    pub scale_percentile: f64,
    /// No onset reads more than this.
    pub odf_ceiling: f64,
    /// The window (s) a band's level is measured against, for the beat's onset strength.
    pub local_seconds: f64,
    /// A band's local level is at least this fraction of its mean over the song.
    pub local_floor: f64,
    /// Pulse clarity from this much counts a little as a pulse, and fully `clarity_range` above.
    pub clarity_from: f64,
    pub clarity_range: f64,
    /// Below this pulse the song has no beats.
    pub min_pulse: f64,
    /// The percentile of the windows' pulse that is the song's.
    pub pulse_percentile: f64,
    /// A step of more than this many periods between beats has a beat missing.
    pub skipped_beat: f64,
    /// How many beats the half-beat check compares, either side; it needs more than half as many
    /// beats as that (`half_beat_span / 2`) before it runs.
    pub half_beat_span: usize,
    /// How many beats the tempo is read over.
    pub bpm_span: usize,
    /// Kick and snare strength are read within this many frames of a beat.
    pub near_frames: usize,
    /// Meter and downbeats need more beats than this.
    pub meter_min_beats: usize,
    /// The meters tried, with their priors.
    pub meters: Vec<(usize, f64)>,
    /// What each feature says about a downbeat: harmony change, kick, snare, loudness rise.
    pub downbeat_weights: [f64; 4],
    /// How far the best meter and downbeat phase must lead the next to be sure.
    pub meter_margin: f64,
    /// Beat strength is `sigmoid(strength_slope ln(onset / strength_full))`: sound is as likely as not at `strength_full`, and `strength_slope` is the slope of that logit.
    pub strength_full: f64,
    pub strength_slope: f64,
    /// The width (s) of the Gaussian that smooths the percussive and harmonic energy.
    pub percussive_sigma: f64,
    /// The brightness curve spans these percentiles of the moments with sound.
    pub bright_low_percentile: f64,
    pub bright_high_percentile: f64,
    /// The loudness (0 to 1) above which a moment has sound, for the brightness curve.
    pub bright_sound: f32,
    /// The loudness curve spans the floor to the top percentile of the song, at most `loud_range_db` dB.
    pub loud_top_percentile: f64,
    pub loud_floor_percentile: f64,
    /// The dynamic range kept, in dB (librosa's `power_to_db` keeps 80; 40 here).
    pub loud_range_db: f64,
    /// The drum weight ramps from 0 at the song's measure `drum_a` to 1 at `drum_b` (see
    /// `drum`): the median, over the low stream's events, of the mid band's percussive share.
    /// With `drum_a >= drum_b` the weight is a step at `drum_b`.
    pub drum_a: f64,
    pub drum_b: f64,
    /// Whose events the measure reads: 0 the low stream's (measure (iii)), 1 the mid stream's
    /// (measure (i)).
    pub drum_stream: usize,
    /// The window (s) of the local drum weight: the events of the measure stream this far either
    /// side of an event give its window weight (see `drum::relabel`).
    pub drum_window: f64,
    /// Events of the harmonic stream closer than this (s) after a relabel are one (single
    /// linkage, at the cluster's mean time).
    pub drum_merge: f64,

    // ---- tempo.rs
    /// The multiples of a lag its autocorrelation is scored together with, and their weights.
    pub multiples: Vec<(f64, f64)>,
    /// The tempo range (madmom uses 40 to 250 BPM; 50 to 220 here).
    pub min_bpm: f64,
    pub max_bpm: f64,
    /// The tempo prior's centre (bpm). When a tempo and its double fit about as well, the one
    /// nearer this wins; it sits above 120 so that the faster reading wins (librosa's `tempo`
    /// default is `start_bpm=120`).
    pub prior_bpm: f64,
    /// The tempo windows' length and step (s). The window follows librosa's `tempo` default
    /// `ac_size=8.0`.
    pub tempo_win: f64,
    pub tempo_step: f64,
    /// The perceived speed is measured over `feel_win` seconds every `feel_step` seconds.
    pub feel_win: f64,
    pub feel_step: f64,
    /// The modulation frequencies (Hz) `feel` looks at.
    pub feel_band: (f64, f64),
    /// Music that sounds at least this fast (Hz, see `feel`) is read at the double of a tempo
    /// below `fast_below` bpm: 105 bpm hardcore sounds like 210.
    pub feel_fast: f64,
    pub fast_below: f64,
    /// What changing the tempo costs from one window to the next, per octave squared: counted for
    /// the default step between windows (1 s), then divided by the step `dt` (in seconds).
    pub tempo_change: f64,
    /// The width (octaves) of the window around the song's tempo the path may wander in.
    pub anchor_width: f64,
    /// The least evidence per lag: the log of anything weaker is the same.
    pub evidence_floor: f64,
    /// The cost per squared log of the ratio of a beat interval to the period (librosa's
    /// `beat_track` default is `tightness=100`).
    pub beat_tightness: f64,

    // ---- sections.rs
    /// The loudness's weight against the chroma's and timbre's.
    pub loud_weight: f64,
    /// The self-similarity is compared this many seconds either side of a point, at least
    /// `min_kernel` units. A kernel has at least one unit either side (Foote's definition), which
    /// is the default: the seconds decide wherever a unit is shorter than `compare_seconds`.
    pub compare_seconds: f64,
    pub min_kernel: usize,
    /// Sections are at least this long (s), at least `min_section_units` units (one: a section
    /// is at least a unit, which is the default).
    pub section_seconds: f64,
    pub min_section_units: usize,
    /// A novelty peak counts from this height.
    pub section_threshold: f64,
    /// There are at most this many seconds of song per section.
    pub seconds_per_section: f64,
    /// The downbeat snapping needs the meter at least this sure.
    pub snap_confidence: f64,
    /// Without a beat the units are this long (s).
    pub half_second: f64,
    /// A section is the same as an earlier one from this cosine similarity.
    pub same_section: f64,
    /// The phrase starts' unit (s), kernel half-width (units), peak radius (units) and height,
    /// and the loudness below which a peak is silence.
    pub phrase_unit: f64,
    pub phrase_kernel: usize,
    pub phrase_radius: usize,
    pub phrase_threshold: f64,

    // ---- streams.rs
    /// The gaps (s) the peaks of the low, mid, high and harmonic streams are the highest within.
    /// Peak-picking windows adapted from librosa `onset_detect` defaults (30 ms wait/pre-max, `delta=0.07`, 100 ms averages; tuned here to 60/60/40/100 ms, `delta=0.12`, 250 ms).
    pub pick_gaps: [f64; 4],
    /// A peak is at least `pick_delta` above the mean of the curve around it (`pick_average`
    /// seconds either side) and at least `pick_floor` high.
    pub pick_delta: f32,
    pub pick_average: f64,
    pub pick_floor: f32,
    /// How long (s) a lead has to last to stand on its own.
    pub min_lead: f64,
    /// The lead is looked at every this many seconds.
    pub lead_step: f64,
    /// Width (s) of the Gaussian that smooths the events into how busy a stream is.
    pub busy_sigma: f64,
    /// The percentile of a stream's busyness that reads 1, and the most it reads.
    pub busy_percentile: f64,
    pub busy_ceiling: f64,
    /// Smoothing (s) of a stream's share of the sound, and how far it is made flat.
    pub share_sigma: f64,
    pub share_power: f32,
    /// A stream's salience is its busyness times `share_base` plus its share of the sound.
    pub share_base: f32,
    /// Below this salience no stream leads (and under the loudness gate nothing does).
    pub min_salience: f64,
    /// A stream takes the lead when it is this much more salient, so many steps in a row.
    pub takeover_ratio: f64,
    pub takeover_steps: usize,

    // ---- The pitch gate of the front end, the anticipation curve of the bundle
    /// A coarse frame whose loudness, or whose loudness inside `chroma_range`, is below this (dB, the
    /// scale of `Front::loud`) has no dominant pitch.
    pub pitch_silence_db: f64,
    /// A coarse frame whose power inside `chroma_range` is less than this share of its total power
    /// has no dominant pitch (the edges of a loud DC offset, an out-of-band tone).
    pub pitch_inband_min_share: f64,
    /// The anticipation ramps up over this long (s) before a section boundary it announces.
    pub anticipation_window_s: f64,
    /// A boundary is announced when the next section's energy is this much above the current one's
    /// (0 to 1), or when it repeats an earlier section and its energy is at least
    /// `anticipation_high_energy`.
    pub anticipation_min_rise: f64,
    pub anticipation_high_energy: f64,

    // ---- Odd and changing meter (`meter.rs`), opt-in
    /// Whether the meter search of `meter.rs` runs: the meters 2/4, 5/4, 7/4, 5/8, 7/8, 9/8 and 12/8
    /// beside 3/4 and 4/4, a change of meter inside a song, a tempo a third too slow. Off, the analysis is
    /// `back::rhythm`'s, to the byte.
    pub enable_odd_meter: bool,
    /// A meter that `back::rhythm` does not choose is a candidate in a stretch only where the
    /// audio's autocorrelation at its bar's lag is at least this share of its strongest peak.
    pub odd_support_ratio: f64,
    /// How much better (in accent contrast) a meter that `back::rhythm` does not choose must fit
    /// than the favourites 3/4 and 4/4, for a bar of 8 eighth notes; a longer bar pays more in
    /// proportion, a shorter one less.
    pub odd_margin: f64,
    /// ... and its accent contrast must be at least this much (z-scored accents): a long bar fits
    /// the noise of a short window better than the favourites do.
    pub odd_min_contrast: f64,
    /// The price (in accent contrast) of a change of meter between two windows.
    pub odd_switch_penalty: f64,
    /// A tempo 3/2 as fast is looked at only where the audio's autocorrelation at two thirds of
    /// the beat is at least this share of that at the beat.
    pub odd_triplet_acf_ratio: f64,
    /// ... and it replaces the tempo when the whole song's best path of meters on the faster pulse
    /// fits the accents (the contrast per window, less the price of its changes) better than the
    /// path on the beats' own pulse by this much.
    pub odd_triplet_margin: f64,

    // ---- The semantic prior (`prior.rs`); nothing here acts without a prior
    /// A hint whose confidence is under this is rejected (`prior::SemanticPrior::sanitize`).
    pub prior_min_conf: f64,
    /// Above this measure (the song's or a window's mid-band percussive share) the drum weight is
    /// 1 whatever the prior says: loud real drums cannot be erased. Between `drum_b` and this the
    /// prior may lower the weight (`drum::fused_drum_weight`).
    pub drum_clear_upper: f64,
    /// The weights of the heads in the semantic drum probability: presence at or above 0, solo at
    /// or under 0 (it counts as `1 - value`), instrumental 0 (not read).
    pub prior_w_drum_presence: f64,
    pub prior_w_acoustic_solo: f64,
    pub prior_w_instrumental: f64,
    /// In the ambiguous band the weight is `1 - atten_max * conf * (1 - p_sem)`, at least
    /// `drum_w_min_ambig`.
    pub prior_drum_atten_max: f64,
    pub drum_w_min_ambig: f64,
    /// A tempo that is an octave from the song's choice is a challenger only when its whole-song
    /// score is within this share (`total >= baseline / (1 + tie_delta)`).
    pub prior_tempo_tie_delta: f64,
    /// How far (share) the tempo hint pulls the prior's centre from `prior_bpm` (times its
    /// confidence), at most `prior_tempo_max_shift_oct` octaves.
    pub prior_tempo_alpha: f64,
    pub prior_tempo_max_shift_oct: f64,
    /// The width (octaves) of the prior the two candidates are re-ranked with.
    pub prior_tempo_sigma_oct: f64,
    /// The beat-driven visuals keep `1 - atten * confidence * hint` of their weight.
    pub prior_beatless_atten: f64,
    /// The slow octave is also made a candidate for the beat grid, on any song, when its
    /// whole-song score is at least `1 + slow_tie_margin` times the choice's and the beats of the
    /// fast grid alternate in strength (`slow_parity_ratio`, below); the slow grid then still has to
    /// pass `keeps_slow_grid`.
    pub slow_tie_margin: f64,
    /// The least strong-to-weak ratio of the kick and snare onsets (the median of the ratios of
    /// the strong parity of the beats to the weak one) at which the fast grid is taken for the
    /// eighth notes of a slower beat. `f64::INFINITY` turns the candidate off.
    pub slow_parity_ratio: f64,

    // ---- kick_roll.rs
    /// The least normalised autocorrelation of the low onset curve at the period of the beat over
    /// `k` for a window to hold a kick roll.
    pub roll_peak: f64,
    /// The most it may be half that period later (negative: the hits are apart).
    pub roll_anti: f64,
    /// The share the peak's lag may be off the period over `k`: the hits sit on the beat grid.
    pub roll_lock: f64,
    /// The least hits a minute of a roll.
    pub roll_min_bpm: f64,
    /// The least seconds a roll lasts.
    pub roll_min_seconds: f64,
    /// The least mean percussive share of the sound over a roll.
    pub roll_percussive: f64,
}

impl Default for Params {
    fn default() -> Self {
        let flux = |lo, hi, lag| FluxBand { lo, hi, lag };
        Params {
            median_size: 17,
            median_bins: 17,
            compression: 1000.0,
            chroma_range: (80.0, 5000.0),
            chroma_compression: 100.0,
            timbre_range: (60.0, 10000.0),
            timbre_floor: 1e-8,
            loud_floor: 1e-10,
            raw_low: flux(30.0, 160.0, 2),
            raw_mid: flux(160.0, 4000.0, 2),
            raw_high: flux(5000.0, 11000.0, 2),
            raw_harmonic: flux(250.0, 5000.0, 1),
            band_low: flux(30.0, 160.0, 2),
            band_mid: flux(160.0, 4000.0, 2),
            band_high: flux(5000.0, 11000.0, 2),
            flux_max_size: 3,
            energy_low_end: 160.0,
            energy_mid_end: 4000.0,
            energy_high_start: 5000.0,

            odf_sigma: 1.0,
            scale_percentile: 98.0,
            odf_ceiling: 1.5,
            local_seconds: 3.0,
            local_floor: 0.1,
            clarity_from: 0.1,
            clarity_range: 0.25,
            min_pulse: 0.3,
            pulse_percentile: 75.0,
            skipped_beat: 1.5,
            half_beat_span: 16,
            bpm_span: 16,
            near_frames: 3,
            meter_min_beats: 16,
            meters: vec![(4, 1.0), (3, 0.8)],
            downbeat_weights: [1.0, 0.7, -0.7, 0.3],
            meter_margin: 0.6,
            strength_full: 1.2137,
            strength_slope: 3.1334,
            percussive_sigma: 0.1,
            bright_low_percentile: 5.0,
            bright_high_percentile: 95.0,
            bright_sound: 0.1,
            loud_top_percentile: 99.0,
            loud_floor_percentile: 5.0,
            loud_range_db: 40.0,
            drum_a: 0.0588,
            drum_b: 0.0458,
            drum_stream: 0,
            drum_window: 8.0,
            drum_merge: 0.03,

            multiples: vec![(0.5, 0.5), (1.0, 1.0), (2.0, 1.0), (3.0, 1.0), (4.0, 1.0)],
            min_bpm: 50.0,
            max_bpm: 220.0,
            prior_bpm: 140.0,
            tempo_win: DEFAULT_WINDOW,
            tempo_step: 1.0,
            feel_win: DEFAULT_WINDOW,
            feel_step: 2.0,
            feel_band: (0.5, 12.0),
            feel_fast: 5.8,
            fast_below: 108.0,
            tempo_change: 30.0,
            anchor_width: 0.75,
            evidence_floor: 1e-3,
            beat_tightness: 100.0,

            loud_weight: 2.0,
            compare_seconds: 10.0,
            min_kernel: 1,
            section_seconds: 8.0,
            min_section_units: 1,
            section_threshold: 0.2,
            seconds_per_section: 20.0345,
            snap_confidence: 0.3,
            half_second: 0.508,
            same_section: 0.75,
            phrase_unit: 0.25,
            phrase_kernel: 8,
            phrase_radius: 6,
            phrase_threshold: 0.3,

            pick_gaps: [0.06, 0.06, 0.04, 0.1],
            pick_delta: 0.12,
            pick_average: 0.25,
            pick_floor: 0.2,
            min_lead: 1.5,
            lead_step: 0.25,
            busy_sigma: 0.7,
            busy_percentile: 95.0,
            busy_ceiling: 1.5,
            share_sigma: 1.0,
            share_power: LOG10_2,
            share_base: 0.3,
            min_salience: 0.15,
            takeover_ratio: 1.3,
            takeover_steps: 4,

            pitch_silence_db: -60.0,
            pitch_inband_min_share: 0.05,
            anticipation_window_s: 2.0,
            anticipation_min_rise: 0.25,
            anticipation_high_energy: 0.75,

            enable_odd_meter: false,
            odd_support_ratio: 0.85,
            odd_margin: 1.0,
            odd_min_contrast: 2.0,
            odd_switch_penalty: 5.0,
            odd_triplet_acf_ratio: 0.3,
            odd_triplet_margin: 0.3,

            prior_min_conf: 0.8,
            drum_clear_upper: 0.1176,
            prior_w_drum_presence: 1.0,
            prior_w_acoustic_solo: -1.0,
            prior_w_instrumental: 0.0,
            prior_drum_atten_max: 0.7,
            drum_w_min_ambig: 0.3,
            prior_tempo_tie_delta: 0.1,
            prior_tempo_alpha: 0.5,
            prior_tempo_max_shift_oct: 0.35,
            prior_tempo_sigma_oct: 1.0,
            prior_beatless_atten: 0.8,
            slow_tie_margin: 0.1,
            slow_parity_ratio: 1.2,
            roll_peak: 0.20,
            roll_anti: -0.15,
            roll_lock: 0.04,
            roll_min_bpm: 600.0,
            roll_min_seconds: 4.0,
            roll_percussive: 0.12,
        }
    }
}

/// Why a set of [`Params`] cannot be used: the field and what is wrong with it.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamError {
    pub field: &'static str,
    pub reason: &'static str,
}

impl fmt::Display for ParamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "params.{}: {}", self.field, self.reason)
    }
}

impl std::error::Error for ParamError {}

type Check = Result<(), ParamError>;

fn ensure(ok: bool, field: &'static str, reason: &'static str) -> Check {
    if ok {
        Ok(())
    } else {
        Err(ParamError { field, reason })
    }
}

fn positive(v: f64, field: &'static str) -> Check {
    ensure(
        v.is_finite() && v > 0.0,
        field,
        "must be finite and above 0",
    )
}

fn non_negative(v: f64, field: &'static str) -> Check {
    ensure(
        v.is_finite() && v >= 0.0,
        field,
        "must be finite and at least 0",
    )
}

fn fraction(v: f64, field: &'static str) -> Check {
    ensure(
        v.is_finite() && (0.0..=1.0).contains(&v),
        field,
        "must be between 0 and 1",
    )
}

fn percentile(v: f64, field: &'static str) -> Check {
    ensure(
        v.is_finite() && (0.0..=100.0).contains(&v),
        field,
        "must be between 0 and 100",
    )
}

fn at_least_one(v: usize, field: &'static str) -> Check {
    ensure(v >= 1, field, "must be at least 1")
}

fn ordered(range: (f64, f64), field: &'static str) -> Check {
    ensure(
        range.0.is_finite() && range.1.is_finite() && 0.0 < range.0 && range.0 < range.1,
        field,
        "must be two finite frequencies, 0 < low < high",
    )
}

/// The bin of `hz` in an `N`-point spectrum is inside it (rounded, as `front::hz_bin` does).
fn in_spectrum(hz: f64, field: &'static str) -> Check {
    ensure(
        hz.is_finite() && hz >= 0.0 && hz <= (SR / 2) as f64,
        field,
        "must be a frequency from 0 Hz to the Nyquist frequency",
    )
}

impl FluxBand {
    fn validate(&self, field: &'static str) -> Check {
        in_spectrum(self.lo, field)?;
        in_spectrum(self.hi, field)?;
        // The band must hold at least one bin once its edges are rounded.
        let bin = |hz: f64| (hz * N as f64 / SR as f64).round();
        ensure(
            bin(self.lo) < bin(self.hi),
            field,
            "must hold at least one bin",
        )?;
        at_least_one(self.lag, field)
    }
}

impl Params {
    /// The front-end numbers of `origin/master` `2527a29d3`, written out so that no later tuning
    /// of [`Params::default`] can move them. `compat_v1` makes its front end with these, and
    /// [`crate::back::onset_strength`] reads its two onset-strength fields from them. The other fields are those of the defaults: `compat_v1` does not read
    /// them (its back end is a frozen mirror with its own constants).
    pub fn v1_frozen() -> Params {
        let flux = |lo, hi, lag| FluxBand { lo, hi, lag };
        Params {
            median_size: 17,
            median_bins: 17,
            compression: 1000.0,
            chroma_range: (80.0, 5000.0),
            chroma_compression: 100.0,
            timbre_range: (60.0, 10000.0),
            timbre_floor: 1e-8,
            loud_floor: 1e-10,
            raw_low: flux(30.0, 160.0, 2),
            raw_mid: flux(160.0, 4000.0, 2),
            raw_high: flux(5000.0, 11000.0, 2),
            raw_harmonic: flux(250.0, 5000.0, 4),
            band_low: flux(30.0, 160.0, 2),
            band_mid: flux(160.0, 4000.0, 2),
            band_high: flux(5000.0, 11000.0, 2),
            flux_max_size: 3,
            energy_low_end: 160.0,
            energy_mid_end: 4000.0,
            energy_high_start: 5000.0,
            local_seconds: 3.0,
            local_floor: 0.1,
            pitch_silence_db: -60.0,
            pitch_inband_min_share: 0.05,
            enable_odd_meter: false,
            ..Params::default()
        }
    }

    /// Whether these numbers can be analysed with: sizes of at least 1, an odd median, ordered
    /// ranges, fractions between 0 and 1, steps of at least one frame. `Params::default()` passes.
    /// It does not judge whether a set is a good one, only whether the analysis can run with it
    /// without panicking or reading outside its arrays.
    pub fn validate(&self) -> Result<(), ParamError> {
        let p = self;
        // front.rs
        ensure(
            p.median_size >= 1 && p.median_size % 2 == 1,
            "median_size",
            "must be odd and at least 1",
        )?;
        ensure(
            p.median_bins >= 1 && p.median_bins % 2 == 1,
            "median_bins",
            "must be odd and at least 1",
        )?;
        positive(f64::from(p.compression), "compression")?;
        ordered(p.chroma_range, "chroma_range")?;
        positive(f64::from(p.chroma_compression), "chroma_compression")?;
        ordered(p.timbre_range, "timbre_range")?;
        positive(f64::from(p.timbre_floor), "timbre_floor")?;
        positive(f64::from(p.loud_floor), "loud_floor")?;
        for (band, name) in [
            (&p.raw_low, "raw_low"),
            (&p.raw_mid, "raw_mid"),
            (&p.raw_high, "raw_high"),
            (&p.raw_harmonic, "raw_harmonic"),
            (&p.band_low, "band_low"),
            (&p.band_mid, "band_mid"),
            (&p.band_high, "band_high"),
        ] {
            band.validate(name)?;
        }
        at_least_one(p.flux_max_size, "flux_max_size")?;
        in_spectrum(p.energy_low_end, "energy_low_end")?;
        in_spectrum(p.energy_mid_end, "energy_mid_end")?;
        in_spectrum(p.energy_high_start, "energy_high_start")?;
        ensure(
            p.energy_low_end <= p.energy_mid_end && p.energy_mid_end <= p.energy_high_start,
            "energy_low_end",
            "the energy edges must be in order: low end, mid end, high start",
        )?;
        // back.rs
        positive(p.odf_sigma, "odf_sigma")?;
        percentile(p.scale_percentile, "scale_percentile")?;
        positive(p.odf_ceiling, "odf_ceiling")?;
        ensure(
            p.local_seconds.is_finite() && p.local_seconds * FPS >= 1.0,
            "local_seconds",
            "must be at least one frame",
        )?;
        fraction(p.local_floor, "local_floor")?;
        ensure(p.clarity_from.is_finite(), "clarity_from", "must be finite")?;
        positive(p.clarity_range, "clarity_range")?;
        fraction(p.min_pulse, "min_pulse")?;
        percentile(p.pulse_percentile, "pulse_percentile")?;
        positive(p.skipped_beat, "skipped_beat")?;
        at_least_one(p.half_beat_span, "half_beat_span")?;
        at_least_one(p.bpm_span, "bpm_span")?;
        ensure(
            !p.meters.is_empty(),
            "meters",
            "must list at least one meter",
        )?;
        for &(beats, prior) in &p.meters {
            ensure(
                (2..=7).contains(&beats),
                "meters",
                "beats per bar must be from 2 to 7",
            )?;
            positive(prior, "meters")?;
        }
        ensure(
            p.downbeat_weights.iter().all(|w| w.is_finite()),
            "downbeat_weights",
            "must be finite",
        )?;
        positive(p.strength_full, "strength_full")?;
        positive(p.meter_margin, "meter_margin")?;
        positive(p.strength_slope, "strength_slope")?;
        positive(p.percussive_sigma, "percussive_sigma")?;
        percentile(p.bright_low_percentile, "bright_low_percentile")?;
        percentile(p.bright_high_percentile, "bright_high_percentile")?;
        ensure(
            p.bright_low_percentile < p.bright_high_percentile,
            "bright_low_percentile",
            "must be below bright_high_percentile",
        )?;
        fraction(f64::from(p.bright_sound), "bright_sound")?;
        percentile(p.loud_top_percentile, "loud_top_percentile")?;
        percentile(p.loud_floor_percentile, "loud_floor_percentile")?;
        positive(p.loud_range_db, "loud_range_db")?;
        fraction(p.drum_a, "drum_a")?;
        fraction(p.drum_b, "drum_b")?;
        ensure(
            p.drum_stream <= 1,
            "drum_stream",
            "must be 0 (low) or 1 (mid)",
        )?;
        positive(p.drum_window, "drum_window")?;
        non_negative(p.drum_merge, "drum_merge")?;
        // tempo.rs
        ensure(
            !p.multiples.is_empty(),
            "multiples",
            "must list at least one multiple",
        )?;
        for &(multiple, weight) in &p.multiples {
            positive(multiple, "multiples")?;
            non_negative(weight, "multiples")?;
        }
        positive(p.min_bpm, "min_bpm")?;
        positive(p.max_bpm, "max_bpm")?;
        ensure(p.min_bpm < p.max_bpm, "min_bpm", "must be below max_bpm")?;
        // The tempo lags are whole frames: there must be at least one, and one beat of the
        // fastest tempo must be at least a frame.
        ensure(
            p.max_bpm <= 60.0 * FPS,
            "max_bpm",
            "must be at most one beat per frame",
        )?;
        // The meter looks at a bar of at least `MIN_LAG_BEATS` beats and `MIN_LAG_S` seconds: a
        // tempo for which that many beats are shorter is not one it can read a bar from.
        ensure(
            p.max_bpm <= 60.0 * crate::meter::MIN_LAG_BEATS / crate::meter::MIN_LAG_S,
            "max_bpm",
            "must be at most the tempo whose least bar is the meter's least lag",
        )?;
        positive(p.prior_bpm, "prior_bpm")?;
        ensure(
            p.tempo_win.is_finite() && p.tempo_win * FPS >= 1.0,
            "tempo_win",
            "must be at least one frame",
        )?;
        ensure(
            p.tempo_step.is_finite() && p.tempo_step * FPS >= 1.0,
            "tempo_step",
            "must be at least one frame",
        )?;
        ensure(
            p.feel_win.is_finite() && p.feel_win * FPS >= 2.0,
            "feel_win",
            "must be at least two frames",
        )?;
        ensure(
            p.feel_step.is_finite() && p.feel_step * FPS >= 1.0,
            "feel_step",
            "must be at least one frame",
        )?;
        ordered(p.feel_band, "feel_band")?;
        non_negative(p.feel_fast, "feel_fast")?;
        positive(p.fast_below, "fast_below")?;
        non_negative(p.tempo_change, "tempo_change")?;
        positive(p.anchor_width, "anchor_width")?;
        ensure(
            p.evidence_floor.is_finite() && 0.0 < p.evidence_floor && p.evidence_floor <= 1.0,
            "evidence_floor",
            "must be above 0 and at most 1",
        )?;
        non_negative(p.beat_tightness, "beat_tightness")?;
        // sections.rs
        non_negative(p.loud_weight, "loud_weight")?;
        positive(p.compare_seconds, "compare_seconds")?;
        at_least_one(p.min_kernel, "min_kernel")?;
        positive(p.section_seconds, "section_seconds")?;
        at_least_one(p.min_section_units, "min_section_units")?;
        fraction(p.section_threshold, "section_threshold")?;
        positive(p.seconds_per_section, "seconds_per_section")?;
        fraction(p.snap_confidence, "snap_confidence")?;
        ensure(
            p.half_second.is_finite() && p.half_second * CFPS >= 1.0,
            "half_second",
            "must be at least one coarse frame",
        )?;
        ensure(
            p.same_section.is_finite() && (-1.0..=1.0).contains(&p.same_section),
            "same_section",
            "must be a cosine similarity, between -1 and 1",
        )?;
        ensure(
            p.phrase_unit.is_finite() && p.phrase_unit * CFPS >= 1.0,
            "phrase_unit",
            "must be at least one coarse frame",
        )?;
        at_least_one(p.phrase_kernel, "phrase_kernel")?;
        fraction(p.phrase_threshold, "phrase_threshold")?;
        // streams.rs
        for &gap in &p.pick_gaps {
            non_negative(gap, "pick_gaps")?;
        }
        non_negative(f64::from(p.pick_delta), "pick_delta")?;
        ensure(
            p.pick_average.is_finite() && p.pick_average * 2.0 * FPS >= 3.0,
            "pick_average",
            "must be at least three frames: a mean centred on a frame has one either side",
        )?;
        non_negative(f64::from(p.pick_floor), "pick_floor")?;
        non_negative(p.min_lead, "min_lead")?;
        ensure(
            p.lead_step.is_finite() && p.lead_step * FPS >= 1.0,
            "lead_step",
            "must be at least one frame",
        )?;
        positive(p.busy_sigma, "busy_sigma")?;
        percentile(p.busy_percentile, "busy_percentile")?;
        positive(p.busy_ceiling, "busy_ceiling")?;
        positive(p.share_sigma, "share_sigma")?;
        non_negative(f64::from(p.share_power), "share_power")?;
        non_negative(f64::from(p.share_base), "share_base")?;
        non_negative(p.min_salience, "min_salience")?;
        positive(p.takeover_ratio, "takeover_ratio")?;
        at_least_one(p.takeover_steps, "takeover_steps")?;
        // the pitch gate and the anticipation curve
        ensure(
            p.pitch_silence_db.is_finite(),
            "pitch_silence_db",
            "must be finite",
        )?;
        fraction(p.pitch_inband_min_share, "pitch_inband_min_share")?;
        positive(p.anticipation_window_s, "anticipation_window_s")?;
        fraction(p.anticipation_min_rise, "anticipation_min_rise")?;
        fraction(p.anticipation_high_energy, "anticipation_high_energy")?;
        // odd and changing meter
        fraction(p.odd_support_ratio, "odd_support_ratio")?;
        ensure(
            p.odd_min_contrast.is_finite() && p.odd_min_contrast >= 0.0,
            "odd_min_contrast",
            "must be finite and not negative",
        )?;
        ensure(
            p.odd_margin.is_finite() && p.odd_margin >= 0.0,
            "odd_margin",
            "must be finite and not negative",
        )?;
        ensure(
            p.odd_switch_penalty.is_finite() && p.odd_switch_penalty >= 0.0,
            "odd_switch_penalty",
            "must be finite and not negative",
        )?;
        positive(p.odd_triplet_acf_ratio, "odd_triplet_acf_ratio")?;
        ensure(
            p.odd_triplet_margin.is_finite(),
            "odd_triplet_margin",
            "must be finite",
        )?;
        // the semantic prior
        fraction(p.prior_min_conf, "prior_min_conf")?;
        fraction(p.drum_clear_upper, "drum_clear_upper")?;
        ensure(
            p.drum_clear_upper >= p.drum_b,
            "drum_clear_upper",
            "must not be below drum_b",
        )?;
        ensure(
            p.prior_w_drum_presence.is_finite() && p.prior_w_drum_presence >= 0.0,
            "prior_w_drum_presence",
            "must be finite and not negative",
        )?;
        ensure(
            p.prior_w_acoustic_solo.is_finite() && p.prior_w_acoustic_solo <= 0.0,
            "prior_w_acoustic_solo",
            "must be finite and not positive",
        )?;
        ensure(
            p.prior_w_instrumental.is_finite(),
            "prior_w_instrumental",
            "must be finite",
        )?;
        fraction(p.prior_drum_atten_max, "prior_drum_atten_max")?;
        fraction(p.drum_w_min_ambig, "drum_w_min_ambig")?;
        ensure(
            p.prior_tempo_tie_delta.is_finite() && p.prior_tempo_tie_delta >= 0.0,
            "prior_tempo_tie_delta",
            "must be finite and not negative",
        )?;
        fraction(p.prior_tempo_alpha, "prior_tempo_alpha")?;
        ensure(
            p.prior_tempo_max_shift_oct.is_finite()
                && (0.0..=0.35).contains(&p.prior_tempo_max_shift_oct),
            "prior_tempo_max_shift_oct",
            "must be between 0 and 0.35",
        )?;
        positive(p.prior_tempo_sigma_oct, "prior_tempo_sigma_oct")?;
        fraction(p.prior_beatless_atten, "prior_beatless_atten")?;
        ensure(
            p.slow_tie_margin.is_finite() && p.slow_tie_margin >= 0.0,
            "slow_tie_margin",
            "must be finite and not negative",
        )?;
        // Infinity is the switch that turns the parity candidate off.
        ensure(
            !p.slow_parity_ratio.is_nan() && p.slow_parity_ratio >= 1.0,
            "slow_parity_ratio",
            "must be at least 1 (infinity turns it off)",
        )?;
        ensure(
            p.roll_peak.is_finite() && p.roll_peak > 0.0 && p.roll_peak <= 1.0,
            "roll_peak",
            "must be in (0, 1]",
        )?;
        ensure(
            p.roll_anti.is_finite() && (-1.0..=0.0).contains(&p.roll_anti),
            "roll_anti",
            "must be between -1 and 0",
        )?;
        fraction(p.roll_lock, "roll_lock")?;
        positive(p.roll_min_bpm, "roll_min_bpm")?;
        positive(p.roll_min_seconds, "roll_min_seconds")?;
        fraction(p.roll_percussive, "roll_percussive")?;
        Ok(())
    }
}

/// The default of both analysis windows, [`Params::tempo_win`] and [`Params::feel_win`], in
/// seconds: one number so that the two default windows cannot drift apart. They stay two fields,
/// so that a sweep can move one without the other.
const DEFAULT_WINDOW: f64 = 8.0;

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    /// A sweep's mistake: the field it should be refused for, and how to make it.
    type Mistake = (&'static str, fn(&mut Params));

    /// `share_power` is the sone exponent: loudness doubles for each 10 phon, a factor of 10 in
    /// energy, so loudness goes as energy to the power log10 2 = 0.30103.
    #[test]
    fn the_share_power_is_the_sone_exponent() {
        let want = 2.0f64.log10();
        assert!((f64::from(Params::default().share_power) - want).abs() < 1e-7);
        assert!((0.301..0.3011).contains(&Params::default().share_power));
        assert!((10f64.powf(10.0 * want / 10.0) - 2.0).abs() < 1e-12);
    }

    #[test]
    fn the_two_default_windows_are_one_number_and_two_fields() {
        let d = Params::default();
        assert_eq!((d.tempo_win, d.feel_win), (8.0, 8.0));
        assert_eq!(d.tempo_win, DEFAULT_WINDOW);
        assert_eq!(d.feel_win, DEFAULT_WINDOW);
        let slower = Params {
            tempo_win: 12.0,
            ..Params::default()
        };
        assert_eq!(slower.feel_win, DEFAULT_WINDOW);
        let faster = Params {
            feel_win: 4.0,
            ..Params::default()
        };
        assert_eq!(faster.tempo_win, DEFAULT_WINDOW);
        assert_eq!(faster.validate(), Ok(()));
    }

    #[test]
    fn the_defaults_are_valid() {
        assert_eq!(Params::default().validate(), Ok(()));
    }

    #[test]
    fn what_a_sweep_could_get_wrong_is_refused() {
        let bad: [Mistake; 22] = [
            ("median_size", |p| p.median_size = 16),
            ("median_size", |p| p.median_size = 0),
            ("median_bins", |p| p.median_bins = 16),
            ("median_bins", |p| p.median_bins = 0),
            ("min_bpm", |p| p.min_bpm = p.max_bpm),
            ("max_bpm", |p| p.max_bpm = 7000.0),
            ("max_bpm", |p| p.max_bpm = 270.0),
            ("chroma_range", |p| p.chroma_range = (5000.0, 80.0)),
            ("feel_band", |p| p.feel_band = (0.0, 12.0)),
            ("raw_mid", |p| p.raw_mid.lag = 0),
            ("raw_low", |p| {
                p.raw_low = FluxBand {
                    lo: 100.0,
                    hi: 100.0,
                    lag: 2,
                }
            }),
            ("min_pulse", |p| p.min_pulse = 1.5),
            ("half_second", |p| p.half_second = 0.01),
            ("phrase_kernel", |p| p.phrase_kernel = 0),
            ("meters", |p| p.meters.clear()),
            ("scale_percentile", |p| p.scale_percentile = f64::NAN),
            ("energy_low_end", |p| p.energy_low_end = 5000.0),
            ("drum_a", |p| p.drum_a = 1.5),
            ("drum_window", |p| p.drum_window = 0.0),
            ("drum_merge", |p| p.drum_merge = -0.01),
            ("drum_stream", |p| p.drum_stream = 2),
            ("drum_b", |p| p.drum_b = 1.5),
        ];
        for (field, change) in bad {
            let mut p = Params::default();
            change(&mut p);
            let err = p.validate().expect_err(field);
            assert_eq!(err.field, field, "{err}");
        }
    }

    #[test]
    fn v1_frozen_front_numbers_do_not_follow_the_defaults() {
        // `compat_v1` makes its front end with these. Written out as literals, so that a later
        // edit of `Params::default()` cannot move the frozen front end (or its cache key).
        let f = Params::v1_frozen();
        assert_eq!((f.median_size, f.median_bins), (17, 17));
        assert_eq!(f.compression, 1000.0);
        assert_eq!(f.chroma_range, (80.0, 5000.0));
        assert_eq!(f.chroma_compression, 100.0);
        assert_eq!(f.timbre_range, (60.0, 10000.0));
        assert_eq!((f.timbre_floor, f.loud_floor), (1e-8, 1e-10));
        assert_eq!(
            f.raw_low,
            FluxBand {
                lo: 30.0,
                hi: 160.0,
                lag: 2
            }
        );
        assert_eq!(
            f.raw_mid,
            FluxBand {
                lo: 160.0,
                hi: 4000.0,
                lag: 2
            }
        );
        assert_eq!(
            f.raw_high,
            FluxBand {
                lo: 5000.0,
                hi: 11000.0,
                lag: 2
            }
        );
        assert_eq!(
            f.raw_harmonic,
            FluxBand {
                lo: 250.0,
                hi: 5000.0,
                lag: 4
            }
        );
        assert_eq!(f.band_low, f.raw_low);
        assert_eq!(f.band_mid, f.raw_mid);
        assert_eq!(f.band_high, f.raw_high);
        assert_eq!(f.flux_max_size, 3);
        assert_eq!(
            (f.energy_low_end, f.energy_mid_end, f.energy_high_start),
            (160.0, 4000.0, 5000.0)
        );
        assert_eq!((f.local_seconds, f.local_floor), (3.0, 0.1));
        assert_eq!(
            (f.pitch_silence_db, f.pitch_inband_min_share),
            (-60.0, 0.05)
        );
        // A moved default moves `default()` and leaves the frozen set where it was.
        let moved = Params {
            pitch_silence_db: -30.0,
            chroma_range: (100.0, 4000.0),
            ..Params::default()
        };
        assert_ne!(moved.pitch_silence_db, f.pitch_silence_db);
        assert_ne!(moved.chroma_range, f.chroma_range);
        assert_eq!(Params::v1_frozen(), f);
    }

    #[test]
    fn the_entry_points_refuse_invalid_params() {
        let p = Params {
            median_size: 16,
            ..Params::default()
        };
        let err = crate::analyze_with(&[0.0; 4096], &p).expect_err("an even median");
        assert!(err.to_string().contains("median_size"), "{err}");
        let source: Box<dyn crate::MediaSource> = Box::new(std::io::Cursor::new(Vec::<u8>::new()));
        let cancel = AtomicBool::new(false);
        let err = crate::analyze_source_with(source, None, "x", &cancel, &p).expect_err("refused");
        assert!(err.to_string().contains("median_size"), "{err}");
        let err = crate::analyze_file_with(
            &fsio::FsIo::new(),
            std::path::Path::new("/nonexistent.wav"),
            &cancel,
            &p,
        )
        .expect_err("refused");
        assert!(err.to_string().contains("median_size"), "{err}");
    }
}
