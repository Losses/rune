//! Layer 3 of the analysis: the `AnalysisBundle`, the analysis as five blocks that carry their
//! own `schema_version`, so that one block can change its layout without the others: the tempo,
//! the motion (beats, meter, streams, lead), the structure (sections and what each is like), the
//! curves, and the basic features of the song as a whole.
//!
//! The `Chart` is the bundle's older, flatter shape and its wire format does not change:
//! [`AnalysisBundle::to_chart`] gives the chart `back` makes, to the byte. A bundle holds the
//! chart's own (rounded) values, so the two never disagree.

use serde::{Deserialize, Serialize};

pub use crate::operators::KeyEstimate;

use crate::chart::{
    ANALYZER, Beat, CHART_VERSION, Chart, Curves, LeadSpan, Meter, Section, Streams,
    Tempo as ChartTempo,
};
use crate::front::{CFPS, EPS, Front};
use crate::loudness::short_term;
use crate::np::round_to;
use crate::operators::{
    ebu_lra_and_percentiles, interval_diversity, ks_key_estimate, pitch_concentration,
};
use crate::params::Params;
use crate::tempo::OctaveEvidence;

/// The bundle container's version: bumped when the blocks' own list or the container's fields
/// change. A block's layout is its own `schema_version`.
pub const CONTAINER_VERSION: u16 = 1;
/// The `schema_version` every block starts at.
pub const SCHEMA_VERSION: u16 = 1;
/// What a bundle says made it. The chart it makes says `chart::ANALYZER`, as it always did.
pub const BUNDLE_ANALYZER: &str = "rune-3";
/// The note value under a beat of a meter that does not say: quarter notes.
pub const DEFAULT_DENOMINATOR: u32 = 4;

fn container_version() -> u16 {
    CONTAINER_VERSION
}

fn schema_version() -> u16 {
    SCHEMA_VERSION
}

fn default_denominator() -> u32 {
    DEFAULT_DENOMINATOR
}

/// What the tempo's octave choice did (see `tempo::OctaveEvidence`); `prior_shifted` is set when the
/// semantic prior's tempo hint moved the song's octave (`tempo::prior_challenger`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TempoAdjustments {
    pub halved_weak_drum: bool,
    pub scaled_3_over_2: bool,
    pub doubled_fast_feel: bool,
    pub prior_shifted: bool,
}

/// The tempo of the song (the global tempo block).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TempoBlock {
    #[serde(default = "schema_version")]
    pub schema_version: u16,
    /// 0 when the music has no clear pulse.
    pub bpm: f64,
    pub confidence: f64,
    /// How fast the whole song sounds, Hz.
    pub feel_hz: f64,
    pub motion_octave: i32,
    /// How much the song sounds like it has drums, 0 to 1.
    pub song_drum_weight: f64,
    #[serde(default)]
    pub adjustments: TempoAdjustments,
    /// Whether a semantic prior took part in the analysis: some hint of it was valid and is read by a
    /// stage (the drum weight, the tempo or the beat's visual weight).
    #[serde(default)]
    pub prior_used: bool,
    /// The stretches where the low hits run at a whole multiple of the beat grid (`kick_roll.rs`);
    /// empty for most songs, and then not written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kick_rolls: Vec<crate::chart::KickRoll>,
}

/// The meter of the song: beats per bar over the note value of a beat.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BundleMeter {
    pub beats_per_bar: u32,
    #[serde(default = "default_denominator")]
    pub denominator: u32,
    pub confidence: f64,
}

/// A stretch of the song in one meter. Segments are half open, `[start, end)` (the last closed
/// at the end of the song), and cover the song with no gap.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeterSegment {
    pub start: f64,
    pub end: f64,
    pub numerator: u32,
    pub denominator: u32,
    pub beats_per_bar: u32,
    /// The length of one beat in quarter notes, as a ratio: 1/1 for a beat of a quarter note.
    pub beat_quarter_num: u16,
    pub beat_quarter_den: u16,
    pub confidence: f64,
}

/// The song's motion: beats and meter, the event streams and the lead.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MotionBlock {
    #[serde(default = "schema_version")]
    pub schema_version: u16,
    pub beats: Vec<Beat>,
    pub meter: BundleMeter,
    pub meter_segments: Vec<MeterSegment>,
    pub streams: Streams,
    pub lead: Vec<LeadSpan>,
}

/// What a section is like, from the coarse curves over `[start, end)`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct SectionStats {
    pub avg_drum_weight: f64,
    pub avg_feel: f64,
    pub avg_note_density: f64,
    pub avg_brightness: f64,
    pub avg_loudness: f64,
}

/// The song's structure: its sections, and one `SectionStats` for each.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StructureBlock {
    #[serde(default = "schema_version")]
    pub schema_version: u16,
    pub sections: Vec<Section>,
    pub section_stats: Vec<SectionStats>,
    /// For each section, how far its gated loudness is over the song's gate, in LU (see
    /// `Chart::section_loudness_lu`); empty in a bundle made before it was measured.
    #[serde(default)]
    pub section_loudness_lu: Vec<f64>,
}

/// The curves, every `hop` seconds; all are as long as the loudness.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CurvesBlock {
    #[serde(default = "schema_version")]
    pub schema_version: u16,
    pub hop: f64,
    pub loudness: Vec<f64>,
    pub brightness: Vec<f64>,
    pub percussive: Vec<f64>,
    pub beat_conf: Vec<f64>,
    pub feel: Vec<f64>,
    pub harmonic_change: Vec<f64>,
    pub note_density: Vec<f64>,
    pub swell: Vec<f64>,
    pub drum_weight: Vec<f64>,
    /// 0 to 1: how much the next section's start is being announced (see [`anticipation`]).
    pub anticipation: Vec<f64>,
    /// The 10th percentile of the gated short-term loudness on the scale of `loudness`, 0 to 1
    /// (see `Chart::loudness_p10`); 0 in a bundle made before it was measured.
    #[serde(default)]
    pub loudness_p10: f64,
    /// The spans `[start, end)` (s) where the S-weighted power is at or under the loudness gate
    /// (see `Chart::silent_spans`); empty in a bundle made before it was measured.
    #[serde(default)]
    pub silent_spans: Vec<[f64; 2]>,
}

/// Features of the whole song that need no beat and no model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BasicFeaturesBlock {
    #[serde(default = "schema_version")]
    pub schema_version: u16,
    /// The loudness range in LU (EBU Tech 3342).
    pub lra_lu: f64,
    pub key: KeyEstimate,
    pub pitch_concentration: f64,
    pub interval_diversity: f64,
    /// The song's mean linear power in 6 and in 12 bands of 60 Hz to 10 kHz, as shares of the
    /// power in all of them: they sum to 1, or are all 0 for a song with no power there.
    pub band_energy_6: [f64; 6],
    pub band_energy_12: [f64; 12],
    /// The 10th, 50th and 95th percentile of the short-term loudness (LUFS) in the range's gates.
    pub loudness_percentiles_lu: [f64; 3],
}

/// The analysis of one song.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnalysisBundle {
    #[serde(default = "container_version")]
    pub container_version: u16,
    pub analyzer: String,
    pub title: String,
    pub audio: String,
    pub duration: f64,
    pub analysis_seconds: f64,
    pub tempo: TempoBlock,
    pub motion: MotionBlock,
    pub structure: StructureBlock,
    pub curves: CurvesBlock,
    pub basic: BasicFeaturesBlock,
}

/// The anticipation curve of `nc` coarse frames of the song with these `sections`: before the
/// start of a section that comes in hard (its energy is `anticipation_min_rise` above the
/// section before it, or it repeats an earlier one at `anticipation_high_energy` or more) the
/// curve rises linearly from 0, `anticipation_window_s` before the start (not before the start
/// of the section before it), to the new section's confidence at its start. 0 elsewhere, and
/// everywhere for a song of fewer than two sections.
pub fn anticipation(sections: &[Section], nc: usize, params: &Params) -> Vec<f64> {
    let spans: Vec<AnticipationSpan> = sections
        .iter()
        .map(|s| AnticipationSpan {
            start: s.start,
            energy: s.energy,
            repeat: s.repeat,
            confidence: s.confidence,
        })
        .collect();
    anticipation_spans(&spans, nc, params)
}

/// What [`anticipation_spans`] reads of a section: the chart's [`Section`] without its end and
/// label, so that a reader that keeps its own sections (the visualizer's chart) makes the same
/// curve from them as the analysis does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnticipationSpan {
    /// Seconds.
    pub start: f64,
    pub energy: f64,
    /// How often the section's label has come before.
    pub repeat: u32,
    pub confidence: f64,
}

/// [`anticipation`] of sections given as spans: the one place the curve is made, so that the
/// bundle's curve and the one a reader of an older chart makes from its sections are the same to
/// the bit.
pub fn anticipation_spans(spans: &[AnticipationSpan], nc: usize, params: &Params) -> Vec<f64> {
    let mut out = vec![0.0_f64; nc];
    for pair in spans.windows(2) {
        let (cur, next) = (&pair[0], &pair[1]);
        let hard = next.energy - cur.energy >= params.anticipation_min_rise
            || (next.repeat >= 1 && next.energy >= params.anticipation_high_energy);
        if !hard {
            continue;
        }
        let b = next.start;
        let ramp_start = (b - params.anticipation_window_s).max(cur.start);
        let peak = next.confidence.clamp(0.0, 1.0);
        if b - ramp_start <= 0.0 || !b.is_finite() || !ramp_start.is_finite() {
            continue;
        }
        // Only the frames of the ramp: one frame either side of the bounds covers the rounding of
        // `i / CFPS`, and the test below keeps the exact `[ramp_start, b)`.
        let first = ((ramp_start * CFPS).ceil().max(0.0) as usize).saturating_sub(1);
        let last = ((b * CFPS).ceil().max(0.0) as usize)
            .saturating_add(1)
            .min(out.len());
        for (i, v) in out.iter_mut().enumerate().take(last).skip(first) {
            let t = i as f64 / CFPS;
            if t >= ramp_start && t < b {
                let ramp = round_to(peak * (t - ramp_start) / (b - ramp_start), 3);
                *v = v.max(ramp);
            }
        }
    }
    out
}

/// The mean of `curve` over the frames of `[start, end)` (frame `i` is at `i / CFPS`); where the
/// section holds no frame, the frame at its start, and 0 for a song with no frames.
fn mean_over(curve: &[f64], start: f64, end: f64) -> f64 {
    if curve.is_empty() {
        return 0.0;
    }
    let first = (start * CFPS).ceil().max(0.0) as usize;
    let last = ((end * CFPS).ceil().max(0.0) as usize).min(curve.len());
    if first < last {
        curve[first..last].iter().sum::<f64>() / (last - first) as f64
    } else {
        curve[((start * CFPS).floor().max(0.0) as usize).min(curve.len() - 1)]
    }
}

/// One `SectionStats` for each section, from the chart's curves.
pub fn section_stats(sections: &[Section], curves: &Curves) -> Vec<SectionStats> {
    sections
        .iter()
        .map(|s| SectionStats {
            avg_drum_weight: mean_over(&curves.drum_weight, s.start, s.end),
            avg_feel: mean_over(&curves.feel, s.start, s.end),
            avg_note_density: mean_over(&curves.note_density, s.start, s.end),
            avg_brightness: mean_over(&curves.brightness, s.start, s.end),
            avg_loudness: mean_over(&curves.loudness, s.start, s.end),
        })
        .collect()
}

/// The shares of the song's power in each of the `N` bands: the frames' power summed per band
/// over the power summed over all bands. All zeros when the mean frame holds no power (the
/// test is on the mean, so a song's length does not change what counts as silence).
fn band_energy<const N: usize>(frames: &[[f32; N]]) -> [f64; N] {
    let mut total = [0.0f64; N];
    for frame in frames {
        total
            .iter_mut()
            .zip(frame)
            .for_each(|(t, &v)| *t += f64::from(v));
    }
    let all: f64 = total.iter().sum();
    if frames.is_empty() || all <= EPS * frames.len() as f64 {
        return [0.0; N];
    }
    total.map(|t| t / all)
}

/// The bundle of a chart `back` made of the first `nc` coarse frames of `f`: the chart's values
/// in their blocks, with what the blocks add (`octave` is what decided the tempo's octave).
pub(crate) fn from_chart(
    chart: Chart,
    octave: Option<&OctaveEvidence>,
    odd: Option<&crate::meter::Plan>,
    prior_used: bool,
    f: &Front,
    nc: usize,
    params: &Params,
) -> AnalysisBundle {
    let Chart {
        title,
        audio,
        duration,
        analysis_seconds,
        tempo,
        beats,
        meter,
        sections,
        streams,
        lead,
        curves,
        drum_weight,
        section_loudness_lu,
        loudness_p10,
        silent_spans,
        kick_rolls,
        ..
    } = chart;
    let st = short_term(&f.k_power[..nc]);
    let (lra, percentiles) = ebu_lra_and_percentiles(&st);
    let dominant = &f.dominant_pitch[..nc];
    let stats = section_stats(&sections, &curves);
    let anticipation = anticipation(&sections, nc, params);
    let meter_segments = match odd {
        // The meter search's own segments, the last one running to the end of the song.
        Some(plan) => {
            let mut segments = plan.segments.clone();
            if let Some(last) = segments.last_mut() {
                last.end = duration;
            }
            segments
        }
        None => vec![MeterSegment {
            start: 0.0,
            end: duration,
            numerator: meter.beats_per_bar,
            denominator: DEFAULT_DENOMINATOR,
            beats_per_bar: meter.beats_per_bar,
            beat_quarter_num: 1,
            beat_quarter_den: 1,
            confidence: meter.confidence,
        }],
    };
    let denominator = odd.map_or(DEFAULT_DENOMINATOR, |p| p.denominator);
    AnalysisBundle {
        container_version: CONTAINER_VERSION,
        analyzer: BUNDLE_ANALYZER.to_string(),
        title,
        audio,
        duration,
        analysis_seconds,
        tempo: TempoBlock {
            schema_version: SCHEMA_VERSION,
            bpm: tempo.bpm,
            confidence: tempo.confidence,
            feel_hz: tempo.feel,
            motion_octave: tempo.motion_octave,
            song_drum_weight: drum_weight,
            adjustments: TempoAdjustments {
                halved_weak_drum: octave.is_some_and(|o| o.slow_taken),
                scaled_3_over_2: odd.is_some_and(|p| p.scaled_3_over_2),
                doubled_fast_feel: octave.is_some_and(|o| o.feel_fast_fired),
                prior_shifted: octave.is_some_and(|o| o.prior_shifted),
            },
            prior_used,
            kick_rolls,
        },
        motion: MotionBlock {
            schema_version: SCHEMA_VERSION,
            beats,
            meter: BundleMeter {
                beats_per_bar: meter.beats_per_bar,
                denominator,
                confidence: meter.confidence,
            },
            meter_segments,
            streams,
            lead,
        },
        structure: StructureBlock {
            schema_version: SCHEMA_VERSION,
            sections,
            section_stats: stats,
            section_loudness_lu,
        },
        curves: CurvesBlock {
            schema_version: SCHEMA_VERSION,
            hop: curves.hop,
            loudness: curves.loudness,
            brightness: curves.brightness,
            percussive: curves.percussive,
            beat_conf: curves.beat_conf,
            feel: curves.feel,
            harmonic_change: curves.harmonic_change,
            note_density: curves.note_density,
            swell: curves.swell,
            drum_weight: curves.drum_weight,
            anticipation,
            loudness_p10,
            silent_spans,
        },
        basic: BasicFeaturesBlock {
            schema_version: SCHEMA_VERSION,
            lra_lu: lra,
            key: ks_key_estimate(&f.chroma[..nc], dominant),
            pitch_concentration: pitch_concentration(dominant),
            interval_diversity: interval_diversity(dominant, &f.dominant_octave[..nc]),
            band_energy_6: band_energy(&f.band6[..nc]),
            band_energy_12: band_energy(&f.band12[..nc]),
            loudness_percentiles_lu: percentiles,
        },
    }
}

fn finite(name: &str, v: f64) -> Result<(), String> {
    if v.is_finite() {
        Ok(())
    } else {
        Err(format!("{name} is not finite: {v}"))
    }
}

fn unit(name: &str, v: f64) -> Result<(), String> {
    if v.is_finite() && (0.0..=1.0).contains(&v) {
        Ok(())
    } else {
        Err(format!("{name} is not between 0 and 1: {v}"))
    }
}

fn unit_all(name: &str, v: &[f64]) -> Result<(), String> {
    for (i, &x) in v.iter().enumerate() {
        if !(x.is_finite() && (0.0..=1.0).contains(&x)) {
            return Err(format!("{name}[{i}] is not between 0 and 1: {x}"));
        }
    }
    Ok(())
}

fn finite_all(name: &str, v: &[f64]) -> Result<(), String> {
    for (i, &x) in v.iter().enumerate() {
        if !x.is_finite() {
            return Err(format!("{name}[{i}] is not finite: {x}"));
        }
    }
    Ok(())
}

fn valid_denominator(d: u32) -> bool {
    [2, 4, 8, 16].contains(&d)
}

impl AnalysisBundle {
    /// Whether the bundle is whole: every number finite, every confidence, weight and share
    /// between 0 and 1, the curves as long as one another with a positive hop, the meter
    /// segments in order and covering the song, the bars of the beats counting up (by one at
    /// each downbeat) and one `SectionStats` per section. The first thing wrong is the error.
    pub fn validate(&self) -> Result<(), String> {
        finite("duration", self.duration)?;
        finite("analysis_seconds", self.analysis_seconds)?;
        if self.duration < 0.0 {
            return Err(format!("duration is negative: {}", self.duration));
        }
        self.validate_tempo()?;
        self.validate_motion()?;
        self.validate_structure()?;
        self.validate_curves()?;
        self.validate_basic()
    }

    fn validate_tempo(&self) -> Result<(), String> {
        let t = &self.tempo;
        finite("tempo.bpm", t.bpm)?;
        finite("tempo.feel_hz", t.feel_hz)?;
        unit("tempo.confidence", t.confidence)?;
        unit("tempo.song_drum_weight", t.song_drum_weight)?;
        let mut last_start = f64::NEG_INFINITY;
        for (i, r) in t.kick_rolls.iter().enumerate() {
            finite("tempo.kick_rolls.start", r.start)?;
            finite("tempo.kick_rolls.end", r.end)?;
            finite("tempo.kick_rolls.bpm", r.bpm)?;
            finite("tempo.kick_rolls.measured_bpm", r.measured_bpm)?;
            unit("tempo.kick_rolls.strength", r.strength)?;
            if r.start < 0.0 || r.end <= r.start || r.end > self.duration {
                return Err(format!(
                    "tempo.kick_rolls[{i}] runs [{}, {}] in a song of {} s",
                    r.start, r.end, self.duration
                ));
            }
            if !(2..=4).contains(&r.k) || r.bpm <= 0.0 || r.measured_bpm <= 0.0 {
                return Err(format!(
                    "tempo.kick_rolls[{i}] is {} times the beat at {} a minute",
                    r.k, r.bpm
                ));
            }
            if r.start < last_start {
                return Err(format!("tempo.kick_rolls[{i}] is out of order"));
            }
            last_start = r.start;
        }
        Ok(())
    }

    fn validate_motion(&self) -> Result<(), String> {
        let m = &self.motion;
        unit("motion.meter.confidence", m.meter.confidence)?;
        if !(2..=7).contains(&m.meter.beats_per_bar) || !valid_denominator(m.meter.denominator) {
            return Err(format!(
                "motion.meter is {} beats per bar over {}",
                m.meter.beats_per_bar, m.meter.denominator
            ));
        }
        let segs = &m.meter_segments;
        let (first, last) = (
            segs.first().ok_or("meter_segments is empty")?,
            segs.last().ok_or("meter_segments is empty")?,
        );
        if first.start != 0.0 || last.end != self.duration {
            return Err(format!(
                "meter_segments cover [{}, {}], not [0, {}]",
                first.start, last.end, self.duration
            ));
        }
        let empty_song = self.duration == 0.0 && segs.len() == 1;
        for (i, s) in segs.iter().enumerate() {
            finite("meter_segments.start", s.start)?;
            finite("meter_segments.end", s.end)?;
            unit("meter_segments.confidence", s.confidence)?;
            if s.end < s.start || (i > 0 && s.start != segs[i - 1].end) {
                return Err(format!(
                    "meter_segments[{i}] is out of order or leaves a gap"
                ));
            }
            if s.end == s.start && !empty_song {
                return Err(format!("meter_segments[{i}] has no length"));
            }
            if s.numerator == 0
                || !(2..=7).contains(&s.beats_per_bar)
                || !valid_denominator(s.denominator)
            {
                return Err(format!(
                    "meter_segments[{i}] is {}/{} with {} beats per bar",
                    s.numerator, s.denominator, s.beats_per_bar
                ));
            }
            if s.beat_quarter_num == 0 || s.beat_quarter_den == 0 {
                return Err(format!("meter_segments[{i}] has a beat of no length"));
            }
            // A bar of `numerator / denominator` whole notes holds `beats_per_bar` beats of
            // `beat_quarter_num / beat_quarter_den` quarter notes.
            let beats = u64::from(s.beats_per_bar)
                * u64::from(s.beat_quarter_num)
                * u64::from(s.denominator);
            let bar = u64::from(s.numerator) * 4 * u64::from(s.beat_quarter_den);
            if beats != bar {
                return Err(format!(
                    "meter_segments[{i}]: {} beats of {}/{} quarter notes do not fill a bar of {}/{}",
                    s.beats_per_bar,
                    s.beat_quarter_num,
                    s.beat_quarter_den,
                    s.numerator,
                    s.denominator
                ));
            }
            // A new meter starts on a downbeat.
            if i > 0 && !m.beats.iter().any(|b| b.pos == 0 && b.t == s.start) {
                return Err(format!(
                    "meter_segments[{i}] starts at {}, which is no downbeat",
                    s.start
                ));
            }
        }
        let seg_of = |t: f64| {
            segs.iter()
                .rev()
                .find(|s| s.start <= t)
                .map_or(first.beats_per_bar, |s| s.beats_per_bar)
        };
        for (i, b) in m.beats.iter().enumerate() {
            finite("beat.t", b.t)?;
            unit("beat.strength", b.strength)?;
            unit("beat.confidence", b.confidence)?;
            if b.t < 0.0 || b.t > self.duration {
                return Err(format!(
                    "beat {i} is at {} s, outside the song [0, {}]",
                    b.t, self.duration
                ));
            }
            if b.pos < 0 || b.pos >= i64::from(seg_of(b.t)) {
                return Err(format!("beat {i} is at position {}", b.pos));
            }
            if let Some(a) = i.checked_sub(1).map(|j| &m.beats[j]) {
                let want = if b.pos == 0 {
                    a.bar.checked_add(1)
                } else {
                    Some(a.bar)
                };
                if b.t <= a.t || Some(b.bar) != want {
                    return Err(format!(
                        "beat {i} (t {}, bar {}, pos {}) does not follow beat {} (t {}, bar {})",
                        b.t,
                        b.bar,
                        b.pos,
                        i - 1,
                        a.t,
                        a.bar
                    ));
                }
            }
        }
        for (t_name, strength_name, events) in [
            (
                "streams.low.t",
                "streams.low.strength",
                &m.streams.low.events,
            ),
            (
                "streams.mid.t",
                "streams.mid.strength",
                &m.streams.mid.events,
            ),
            (
                "streams.high.t",
                "streams.high.strength",
                &m.streams.high.events,
            ),
            (
                "streams.harmonic.t",
                "streams.harmonic.strength",
                &m.streams.harmonic.events,
            ),
            (
                "streams.phrase.t",
                "streams.phrase.strength",
                &m.streams.phrase.events,
            ),
        ] {
            for e in events {
                finite(t_name, e[0])?;
                unit(strength_name, e[1])?;
            }
        }
        for l in &m.lead {
            finite("lead.start", l.start)?;
            finite("lead.end", l.end)?;
            if !(0.0 <= l.start && l.start <= l.end && l.end <= self.duration) {
                return Err(format!(
                    "lead [{}, {}] is not inside the song [0, {}]",
                    l.start, l.end, self.duration
                ));
            }
        }
        Ok(())
    }

    fn validate_structure(&self) -> Result<(), String> {
        let s = &self.structure;
        if s.section_stats.len() != s.sections.len() {
            return Err(format!(
                "{} section_stats for {} sections",
                s.section_stats.len(),
                s.sections.len()
            ));
        }
        let mut previous_end = 0.0;
        for (i, sec) in s.sections.iter().enumerate() {
            finite("section.start", sec.start)?;
            finite("section.end", sec.end)?;
            unit("section.energy", sec.energy)?;
            unit("section.confidence", sec.confidence)?;
            if !(previous_end <= sec.start && sec.start <= sec.end && sec.end <= self.duration) {
                return Err(format!(
                    "section {i} [{}, {}] is out of order, overlaps or leaves the song [0, {}]",
                    sec.start, sec.end, self.duration
                ));
            }
            previous_end = sec.end;
        }
        for st in &s.section_stats {
            unit("section_stats.avg_drum_weight", st.avg_drum_weight)?;
            unit("section_stats.avg_brightness", st.avg_brightness)?;
            unit("section_stats.avg_loudness", st.avg_loudness)?;
            finite("section_stats.avg_feel", st.avg_feel)?;
            finite("section_stats.avg_note_density", st.avg_note_density)?;
        }
        if !s.section_loudness_lu.is_empty() && s.section_loudness_lu.len() != s.sections.len() {
            return Err(format!(
                "{} section_loudness_lu for {} sections",
                s.section_loudness_lu.len(),
                s.sections.len()
            ));
        }
        for &lu in &s.section_loudness_lu {
            finite("structure.section_loudness_lu", lu)?;
            if lu < 0.0 {
                return Err(format!("structure.section_loudness_lu is negative: {lu}"));
            }
        }
        Ok(())
    }

    fn validate_curves(&self) -> Result<(), String> {
        let c = &self.curves;
        if !(c.hop.is_finite() && c.hop > 0.0) {
            return Err(format!("curves.hop is {}", c.hop));
        }
        let nc = c.loudness.len();
        unit("curves.loudness_p10", c.loudness_p10)?;
        let mut previous_end = 0.0;
        for &[start, end] in &c.silent_spans {
            finite("curves.silent_spans", start)?;
            finite("curves.silent_spans", end)?;
            if !(previous_end <= start && start < end) {
                return Err(format!(
                    "curves.silent_spans [{start}, {end}) is out of order or empty"
                ));
            }
            previous_end = end;
        }
        for (name, curve) in [
            ("brightness", &c.brightness),
            ("percussive", &c.percussive),
            ("beat_conf", &c.beat_conf),
            ("feel", &c.feel),
            ("harmonic_change", &c.harmonic_change),
            ("note_density", &c.note_density),
            ("swell", &c.swell),
            ("drum_weight", &c.drum_weight),
            ("anticipation", &c.anticipation),
        ] {
            if curve.len() != nc {
                return Err(format!(
                    "curves.{name} has {} frames, loudness {nc}",
                    curve.len()
                ));
            }
        }
        for (name, curve) in [
            ("curves.loudness", &c.loudness),
            ("curves.brightness", &c.brightness),
            ("curves.percussive", &c.percussive),
            ("curves.beat_conf", &c.beat_conf),
            ("curves.drum_weight", &c.drum_weight),
            ("curves.anticipation", &c.anticipation),
        ] {
            unit_all(name, curve)?;
        }
        for (name, curve) in [
            ("curves.feel", &c.feel),
            ("curves.harmonic_change", &c.harmonic_change),
            ("curves.note_density", &c.note_density),
            ("curves.swell", &c.swell),
        ] {
            finite_all(name, curve)?;
        }
        Ok(())
    }

    fn validate_basic(&self) -> Result<(), String> {
        let b = &self.basic;
        finite("basic.lra_lu", b.lra_lu)?;
        if b.lra_lu < 0.0 {
            return Err(format!("basic.lra_lu is negative: {}", b.lra_lu));
        }
        if b.key.tonic >= 12 {
            return Err(format!("basic.key.tonic is {}", b.key.tonic));
        }
        unit("basic.key.confidence", b.key.confidence)?;
        unit("basic.pitch_concentration", b.pitch_concentration)?;
        unit("basic.interval_diversity", b.interval_diversity)?;
        unit_all("basic.band_energy_6", &b.band_energy_6)?;
        unit_all("basic.band_energy_12", &b.band_energy_12)?;
        finite_all("basic.loudness_percentiles_lu", &b.loudness_percentiles_lu)?;
        let p = b.loudness_percentiles_lu;
        if !(p[0] <= p[1] && p[1] <= p[2]) {
            return Err(format!(
                "basic.loudness_percentiles_lu are not in order: {p:?}"
            ));
        }
        Ok(())
    }

    /// The chart of this bundle, as `back` makes it: the same values in the chart's own layout,
    /// at its own version and `analyzer`. The curves of the chart do not have the
    /// anticipation.
    pub fn to_chart(&self) -> Chart {
        let (t, m, s, c) = (&self.tempo, &self.motion, &self.structure, &self.curves);
        Chart {
            version: CHART_VERSION,
            title: self.title.clone(),
            audio: self.audio.clone(),
            duration: self.duration,
            analysis_seconds: self.analysis_seconds,
            analyzer: ANALYZER.to_string(),
            tempo: ChartTempo {
                bpm: t.bpm,
                confidence: t.confidence,
                feel: t.feel_hz,
                motion_octave: t.motion_octave,
            },
            beats: m.beats.clone(),
            meter: Meter {
                beats_per_bar: m.meter.beats_per_bar,
                confidence: m.meter.confidence,
            },
            meter_tree: None,
            sections: s.sections.clone(),
            streams: m.streams.clone(),
            lead: m.lead.clone(),
            curves: Curves {
                hop: c.hop,
                loudness: c.loudness.clone(),
                brightness: c.brightness.clone(),
                percussive: c.percussive.clone(),
                beat_conf: c.beat_conf.clone(),
                feel: c.feel.clone(),
                harmonic_change: c.harmonic_change.clone(),
                note_density: c.note_density.clone(),
                swell: c.swell.clone(),
                drum_weight: c.drum_weight.clone(),
            },
            drum_weight: t.song_drum_weight,
            lra: round_to(self.basic.lra_lu, 2),
            section_loudness_lu: s.section_loudness_lu.clone(),
            loudness_p10: c.loudness_p10,
            silent_spans: c.silent_spans.clone(),
            kick_rolls: t.kick_rolls.clone(),
        }
    }

    /// The chart of this bundle, consuming the bundle so large vectors and strings are moved
    /// without cloning. Produces output identical to [`Self::to_chart`].
    pub fn into_chart(self) -> Chart {
        let (t, m, s, c) = (self.tempo, self.motion, self.structure, self.curves);
        Chart {
            version: CHART_VERSION,
            title: self.title,
            audio: self.audio,
            duration: self.duration,
            analysis_seconds: self.analysis_seconds,
            analyzer: ANALYZER.to_string(),
            tempo: ChartTempo {
                bpm: t.bpm,
                confidence: t.confidence,
                feel: t.feel_hz,
                motion_octave: t.motion_octave,
            },
            beats: m.beats,
            meter: Meter {
                beats_per_bar: m.meter.beats_per_bar,
                confidence: m.meter.confidence,
            },
            meter_tree: None,
            sections: s.sections,
            streams: m.streams,
            lead: m.lead,
            curves: Curves {
                hop: c.hop,
                loudness: c.loudness,
                brightness: c.brightness,
                percussive: c.percussive,
                beat_conf: c.beat_conf,
                feel: c.feel,
                harmonic_change: c.harmonic_change,
                note_density: c.note_density,
                swell: c.swell,
                drum_weight: c.drum_weight,
            },
            drum_weight: t.song_drum_weight,
            lra: round_to(self.basic.lra_lu, 2),
            section_loudness_lu: s.section_loudness_lu,
            loudness_p10: c.loudness_p10,
            silent_spans: c.silent_spans,
            kick_rolls: t.kick_rolls,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::back::{back_bundle_with, back_with};
    use crate::front::{NO_PITCH, SR, front_with};
    use crate::loudness::FLOOR_LUFS;
    use crate::{analyze, analyze_bundle};
    use std::f64::consts::TAU;

    fn tone(hz: f64, amp: f64, seconds: f64) -> Vec<f32> {
        (0..(seconds * SR as f64) as usize)
            .map(|i| (amp * (TAU * hz * i as f64 / SR as f64).sin()) as f32)
            .collect()
    }

    /// A song with a pulse: a kick on every beat of 120 bpm, noise on the backbeat, and chords
    /// that change every two bars.
    fn music(seconds: f64) -> Vec<f32> {
        let n = (seconds * SR as f64) as usize;
        let mut state = 99u32;
        (0..n)
            .map(|i| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                let t = i as f64 / SR as f64;
                let (beat, into) = ((t / 0.5).floor() as usize, t % 0.5);
                let kick = (-12.0 * into).exp() * (TAU * 55.0 * into).sin();
                let snare = if beat % 2 == 1 {
                    (-25.0 * into).exp() * f64::from(noise)
                } else {
                    0.0
                };
                let root = if (beat / 8) % 2 == 0 { 220.0 } else { 293.66 };
                let chord = [1.0, 1.25, 1.5]
                    .iter()
                    .map(|r| (TAU * root * r * t).sin())
                    .sum::<f64>();
                (0.6 * kick + 0.4 * snare + 0.05 * chord) as f32
            })
            .collect()
    }

    fn assert_no_pitch(b: &AnalysisBundle) {
        assert_eq!(b.basic.key.confidence, 0.0);
        assert_eq!(b.basic.pitch_concentration, 0.0);
        assert_eq!(b.basic.interval_diversity, 0.0);
    }

    #[test]
    fn nothing_and_silence_have_no_range_no_pitch_no_tempo_and_no_band_energy() {
        for x in [vec![], vec![0.0f32; 3 * SR]] {
            let b = analyze_bundle(&x);
            b.validate().expect("valid");
            assert_eq!(b.tempo.bpm, 0.0);
            assert_eq!(b.basic.lra_lu, 0.0);
            assert_eq!(b.basic.loudness_percentiles_lu, [FLOOR_LUFS; 3]);
            assert_eq!(b.basic.key, KeyEstimate::none());
            assert_no_pitch(&b);
            assert_eq!(b.basic.band_energy_6, [0.0; 6]);
            assert_eq!(b.basic.band_energy_12, [0.0; 12]);
            let f = front_with(&x, &Params::default());
            assert!(f.dominant_pitch.iter().all(|&p| p == NO_PITCH));
            assert_eq!(b.to_chart(), analyze(&x));
        }
    }

    #[test]
    fn a_short_sounding_clip_has_real_loudness_percentiles_and_no_tempo() {
        let mut x = tone(440.0, 0.3, 3.0);
        x.extend(tone(330.0, 0.1, 2.0));
        let b = analyze_bundle(&x);
        b.validate().expect("valid");
        assert_eq!(b.tempo.bpm, 0.0);
        let p = b.basic.loudness_percentiles_lu;
        assert!(
            p.iter()
                .all(|v| v.is_finite() && *v > FLOOR_LUFS && *v < 0.0),
            "{p:?}"
        );
        assert!(p[0] <= p[1] && p[1] <= p[2]);
        assert!(b.basic.lra_lu >= 0.0);
        assert_eq!(b.basic.key.tonic, 9);
        let sum6: f64 = b.basic.band_energy_6.iter().sum();
        assert!((sum6 - 1.0).abs() < 1e-9, "{sum6}");
    }

    #[test]
    fn a_full_scale_square_wave_has_real_finite_loudness_percentiles() {
        let x: Vec<f32> = (0..8 * SR)
            .map(|i| if (i / 110) % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        let b = analyze_bundle(&x);
        b.validate().expect("valid");
        let p = b.basic.loudness_percentiles_lu;
        assert!(p.iter().all(|v| v.is_finite() && *v > FLOOR_LUFS), "{p:?}");
        assert!(b.basic.lra_lu.is_finite());
        assert!(b.curves.loudness.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn loud_dc_and_out_of_band_tones_have_no_pitch_and_no_key() {
        let out_of_band = |hz| tone(hz, 0.8, 3.0);
        for x in [vec![0.6f32; 3 * SR], out_of_band(10.0), out_of_band(9000.0)] {
            let b = analyze_bundle(&x);
            b.validate().expect("valid");
            let f = front_with(&x, &Params::default());
            assert!(f.dominant_pitch.iter().all(|&p| p == NO_PITCH));
            assert!(f.dominant_octave.iter().all(|&o| o == NO_PITCH));
            assert_eq!(b.basic.key.confidence, 0.0);
            assert_no_pitch(&b);
        }
    }

    #[test]
    fn the_band_energy_does_not_depend_on_how_long_the_song_repeats() {
        let quiet = [[1e-10_f32; 6]];
        let loud = [[0.5_f32, 0.0, 0.25, 0.0, 0.0, 0.25]];
        for frames in [1usize, 7, 1000] {
            assert_eq!(band_energy(&quiet.repeat(frames)), [0.0; 6], "{frames}");
            let shares = band_energy(&loud.repeat(frames));
            assert_eq!(shares, [0.5, 0.0, 0.25, 0.0, 0.0, 0.25], "{frames}");
        }
        assert_eq!(band_energy::<6>(&[]), [0.0; 6]);
    }

    #[test]
    fn the_band_energy_sums_to_one_over_the_covered_bands_whatever_lies_outside() {
        // A tone in the bands, a loud one under them and a loud one over them.
        let mut x = tone(1000.0, 0.2, 4.0);
        for (hz, amp) in [(20.0, 0.7), (10500.0, 0.7)] {
            x.iter_mut()
                .zip(tone(hz, amp, 4.0))
                .for_each(|(a, b)| *a += b);
        }
        let b = analyze_bundle(&x);
        let (s6, s12): (f64, f64) = (
            b.basic.band_energy_6.iter().sum(),
            b.basic.band_energy_12.iter().sum(),
        );
        assert!(
            (s6 - 1.0).abs() < 1e-9 && (s12 - 1.0).abs() < 1e-9,
            "{s6} {s12}"
        );
        // Each of the 6 is the pair of the 12 it was made of.
        for i in 0..6 {
            let pair = b.basic.band_energy_12[2 * i] + b.basic.band_energy_12[2 * i + 1];
            assert!((b.basic.band_energy_6[i] - pair).abs() < 1e-6);
        }
        // The 1 kHz tone is in the band that holds it.
        let top = (0..6)
            .max_by(|&a, &c| b.basic.band_energy_6[a].total_cmp(&b.basic.band_energy_6[c]))
            .unwrap();
        assert!(top >= 2, "{:?}", b.basic.band_energy_6);
    }

    #[test]
    fn the_bundle_makes_the_chart_the_analysis_makes_to_the_byte() {
        let x = music(18.0);
        let chart = analyze(&x);
        let bundle = analyze_bundle(&x);
        bundle.validate().expect("valid");
        assert!(bundle.tempo.bpm > 0.0 && !bundle.motion.beats.is_empty());
        let made = bundle.to_chart();
        assert_eq!(made, chart);
        assert_eq!(
            serde_json::to_string(&made).unwrap(),
            serde_json::to_string(&chart).unwrap()
        );
        assert_eq!((made.version, made.analyzer.as_str()), (3, "rune-2"));
        assert_eq!(
            (bundle.container_version, bundle.analyzer.as_str()),
            (1, "rune-3")
        );
        // The cut of a prefix: bundle and chart of the first 11 s agree as well.
        let params = Params::default();
        let front = front_with(&x, &params);
        let cut = Some(11 * SR);
        let prefix = back_bundle_with(&front, cut, &params);
        prefix.validate().expect("valid");
        assert_eq!(prefix.to_chart(), back_with(&front, cut, &params));
        assert!(prefix.curves.loudness.len() < bundle.curves.loudness.len());
        assert_eq!(
            prefix.curves.anticipation.len(),
            prefix.curves.loudness.len()
        );
    }

    #[test]
    fn the_blocks_say_their_version_and_the_bundle_survives_json() {
        let b = analyze_bundle(&music(18.0));
        let json = serde_json::to_value(&b).unwrap();
        for block in ["tempo", "motion", "structure", "curves", "basic"] {
            assert_eq!(json[block]["schema_version"], 1, "{block}");
        }
        assert_eq!(json["container_version"], 1);
        assert_eq!(json["analyzer"], "rune-3");
        let back: AnalysisBundle = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back, b);
        // A meter written before it had a denominator reads as quarter notes.
        let meter: BundleMeter =
            serde_json::from_str(r#"{"beats_per_bar": 3, "confidence": 0.5}"#).unwrap();
        assert_eq!(meter.denominator, 4);
        // So does a block written without its version.
        let mut old = json;
        old["basic"]
            .as_object_mut()
            .unwrap()
            .remove("schema_version");
        let read: AnalysisBundle = serde_json::from_value(old).unwrap();
        assert_eq!(read.basic.schema_version, 1);
    }

    #[test]
    fn validate_refuses_what_is_not_whole() {
        let good = analyze_bundle(&music(18.0));
        good.validate().expect("valid");
        assert_eq!(
            good.structure.section_stats.len(),
            good.structure.sections.len()
        );
        let refused = |what: &str, change: &dyn Fn(&mut AnalysisBundle)| {
            let mut b = good.clone();
            change(&mut b);
            assert!(b.validate().is_err(), "{what} was accepted");
        };
        refused("a zero hop", &|b| b.curves.hop = 0.0);
        refused("a NaN", &|b| b.tempo.bpm = f64::NAN);
        refused("a short curve", &|b| {
            b.curves.swell.pop();
        });
        refused("a short anticipation", &|b| {
            b.curves.anticipation.pop();
        });
        refused("a confidence over 1", &|b| b.tempo.confidence = 1.5);
        refused("a curve over 1", &|b| b.curves.loudness[3] = 1.2);
        refused("a gap in the meter", &|b| {
            b.motion.meter_segments[0].end = 1.0;
            let mut tail = b.motion.meter_segments[0].clone();
            tail.start = 2.0;
            tail.end = b.duration;
            b.motion.meter_segments.push(tail);
        });
        refused("segments short of the song", &|b| {
            b.motion.meter_segments[0].end -= 1.0
        });
        refused("no segments", &|b| b.motion.meter_segments.clear());
        refused("a bar that jumps", &|b| b.motion.beats[5].bar += 2);
        refused("a downbeat that keeps its bar", &|b| {
            let i = b
                .motion
                .beats
                .iter()
                .position(|x| x.pos == 0 && x.bar > 0)
                .unwrap();
            b.motion.beats[i].bar -= 1;
        });
        refused("a position past the bar", &|b| b.motion.beats[2].pos = 9);
        refused("stats missing", &|b| {
            b.structure.section_stats.pop();
        });
        refused("a key off the scale", &|b| b.basic.key.tonic = 12);
        refused("unordered percentiles", &|b| {
            b.basic.loudness_percentiles_lu = [-10.0, -20.0, -30.0]
        });
        refused("a share over 1", &|b| b.basic.band_energy_6[0] = 2.0);
    }

    #[test]
    fn validate_refuses_a_meter_beats_and_sections_that_do_not_hold_together() {
        let good = analyze_bundle(&music(18.0));
        good.validate().expect("valid");
        assert!(good.motion.beats.len() > 8, "the fixture has beats");
        let refused = |what: &str, change: &dyn Fn(&mut AnalysisBundle)| {
            let mut b = good.clone();
            change(&mut b);
            assert!(b.validate().is_err(), "{what} was accepted");
        };
        // The meter.
        refused("one beat per bar", &|b| b.motion.meter.beats_per_bar = 1);
        refused("eight beats per bar", &|b| b.motion.meter.beats_per_bar = 8);
        refused("a denominator of 3", &|b| b.motion.meter.denominator = 3);
        refused("a segment of no numerator", &|b| {
            b.motion.meter_segments[0].numerator = 0
        });
        refused("a segment of 9 beats", &|b| {
            b.motion.meter_segments[0].beats_per_bar = 9
        });
        refused("a segment over 3", &|b| {
            b.motion.meter_segments[0].denominator = 3
        });
        refused("a beat of no length", &|b| {
            b.motion.meter_segments[0].beat_quarter_den = 0
        });
        refused("4/4 in beats of 3/2 quarters", &|b| {
            let s = &mut b.motion.meter_segments[0];
            (s.numerator, s.denominator, s.beats_per_bar) = (4, 4, 4);
            (s.beat_quarter_num, s.beat_quarter_den) = (3, 2);
        });
        // A cut of a silent song, at 0.5 s, with no beat to start the second meter on.
        refused("a cut with no downbeat", &|b| {
            b.motion.beats.clear();
            let mut tail = b.motion.meter_segments[0].clone();
            b.motion.meter_segments[0].end = 0.5;
            tail.start = 0.5;
            b.motion.meter_segments.push(tail);
        });
        refused("a segment of no length", &|b| {
            let mut head = b.motion.meter_segments[0].clone();
            head.end = 0.0;
            b.motion.meter_segments[0].start = 0.0;
            b.motion.meter_segments.insert(0, head);
        });
        // The beats.
        refused("a beat before the song", &|b| b.motion.beats[0].t = -0.1);
        refused("a beat after the song", &|b| {
            let n = b.motion.beats.len();
            b.motion.beats[n - 1].t = b.duration + 1.0;
        });
        refused("two beats at one time", &|b| {
            b.motion.beats[4].t = b.motion.beats[3].t
        });
        refused("a bar at the end of the range", &|b| {
            b.motion.beats[0].bar = i64::MAX;
            b.motion.beats[1].pos = 0;
            b.motion.beats[1].bar = i64::MIN;
        });
        // The lead.
        refused("a lead that runs backwards", &|b| {
            b.motion.lead.push(LeadSpan {
                start: 2.0,
                end: 1.0,
                stream: None,
            })
        });
        refused("a lead past the song", &|b| {
            b.motion.lead.push(LeadSpan {
                start: 1.0,
                end: b.duration + 1.0,
                stream: None,
            })
        });
        // The sections.
        let with = |sections: Vec<Section>| {
            let mut b = good.clone();
            b.structure.section_stats = vec![b.structure.section_stats[0]; sections.len()];
            b.structure.section_loudness_lu = vec![0.0; sections.len()];
            b.structure.sections = sections;
            b
        };
        let ok = with(vec![
            section(0.0, 4.0, 0.5, 0, 0.5),
            section(4.0, 9.0, 0.5, 0, 0.5),
        ]);
        ok.validate().expect("ordered sections");
        for (what, sections) in [
            (
                "sections out of order",
                vec![
                    section(4.0, 9.0, 0.5, 0, 0.5),
                    section(0.0, 4.0, 0.5, 0, 0.5),
                ],
            ),
            (
                "sections that overlap",
                vec![
                    section(0.0, 5.0, 0.5, 0, 0.5),
                    section(4.0, 9.0, 0.5, 0, 0.5),
                ],
            ),
            (
                "a section past the song",
                vec![section(0.0, good.duration + 1.0, 0.5, 0, 0.5)],
            ),
            (
                "a section of negative start",
                vec![section(-1.0, 2.0, 0.5, 0, 0.5)],
            ),
            (
                "a section that ends before it starts",
                vec![section(3.0, 2.0, 0.5, 0, 0.5)],
            ),
            ("an energy over 1", vec![section(0.0, 2.0, 1.5, 0, 0.5)]),
            ("a negative energy", vec![section(0.0, 2.0, -0.1, 0, 0.5)]),
        ] {
            assert!(with(sections).validate().is_err(), "{what} was accepted");
        }
    }

    fn section(start: f64, end: f64, energy: f64, repeat: u32, confidence: f64) -> Section {
        Section {
            start,
            end,
            label: "A".into(),
            energy,
            repeat,
            confidence,
        }
    }

    #[test]
    fn the_anticipation_ramps_to_the_confidence_of_a_hard_entry_and_stays_inside_its_section() {
        let p = Params::default();
        let nc = 400;
        // A short first section (1.5 s, under the 2 s window): the ramp starts at its start.
        let hard = [
            section(0.0, 1.5, 0.2, 0, 1.0),
            section(1.5, 20.0, 0.9, 0, 0.8),
        ];
        let a = anticipation(&hard, nc, &p);
        assert_eq!(a.len(), nc);
        assert_eq!(a[0], 0.0);
        let first_after = (1.5 * CFPS).ceil() as usize;
        assert!(
            a[1..first_after].iter().all(|&v| v > 0.0 && v <= 0.8),
            "{:?}",
            &a[..first_after]
        );
        assert!(a[..first_after].windows(2).all(|w| w[0] <= w[1]));
        assert!(a[first_after - 1] > 0.7);
        assert!(a[first_after..].iter().all(|&v| v == 0.0));
        // A long section: only the window before the boundary rises.
        let long = [
            section(0.0, 10.0, 0.2, 0, 1.0),
            section(10.0, 30.0, 0.9, 0, 1.0),
        ];
        let a = anticipation(&long, 700, &p);
        let ramp_from = (8.0 * CFPS).ceil() as usize;
        assert!(a[..ramp_from].iter().all(|&v| v == 0.0));
        assert!(a[ramp_from + 1] > 0.0);
        // A boundary off the grid of frames.
        let off = [
            section(0.0, 5.0, 0.1, 0, 1.0),
            section(5.013, 9.0, 0.5, 0, 0.5),
        ];
        let a = anticipation(&off, 200, &p);
        assert!(a.iter().any(|&v| v > 0.0) && a.iter().all(|&v| (0.0..=0.5).contains(&v)));
        // A boundary that is not a hard entry: no rise, no repeat of a loud section.
        let soft = [
            section(0.0, 5.0, 0.5, 0, 1.0),
            section(5.0, 9.0, 0.6, 0, 1.0),
        ];
        assert!(anticipation(&soft, 200, &p).iter().all(|&v| v == 0.0));
        let quiet_repeat = [
            section(0.0, 5.0, 0.5, 0, 1.0),
            section(5.0, 9.0, 0.6, 1, 1.0),
        ];
        assert!(
            anticipation(&quiet_repeat, 200, &p)
                .iter()
                .all(|&v| v == 0.0)
        );
        // The repeat of a loud section is announced without a rise.
        let loud_repeat = [
            section(0.0, 5.0, 0.9, 0, 1.0),
            section(5.0, 9.0, 0.9, 1, 1.0),
        ];
        assert!(anticipation(&loud_repeat, 200, &p).iter().any(|&v| v > 0.0));
        // Fewer than two sections: nothing to announce.
        assert!(anticipation(&hard[..1], 50, &p).iter().all(|&v| v == 0.0));
        assert_eq!(anticipation(&[], 0, &p), Vec::<f64>::new());
    }

    #[test]
    fn a_section_is_described_by_the_curves_over_it() {
        let c = |v: f64| vec![v; 100];
        let curves = Curves {
            hop: 0.05,
            loudness: (0..100).map(|i| if i < 50 { 0.2 } else { 0.8 }).collect(),
            brightness: c(0.5),
            percussive: c(0.0),
            beat_conf: c(0.0),
            feel: c(3.0),
            harmonic_change: c(0.0),
            note_density: c(2.0),
            swell: c(0.0),
            drum_weight: c(1.0),
        };
        let sections = [
            section(0.0, 2.0, 0.0, 0, 1.0),
            section(2.6, 4.9, 0.0, 0, 1.0),
            section(2.601, 2.602, 0.0, 0, 1.0),
        ];
        let stats = section_stats(&sections, &curves);
        assert_eq!(stats.len(), 3);
        assert!((stats[0].avg_loudness - 0.2).abs() < 1e-9);
        assert!((stats[1].avg_loudness - 0.8).abs() < 1e-9);
        // A section that holds no frame takes the frame at its start.
        assert!((stats[2].avg_loudness - 0.8).abs() < 1e-9);
        assert!((stats[0].avg_feel - 3.0).abs() < 1e-12 && stats[0].avg_drum_weight == 1.0);
        assert_eq!(
            section_stats(
                &sections,
                &Curves {
                    hop: 0.05,
                    ..empty_curves()
                }
            )[0]
            .avg_feel,
            0.0
        );
    }

    fn empty_curves() -> Curves {
        Chart::empty(0.0).curves
    }

    /// A song of many sections: hard entries, soft ones, repeats, and sections that start off the
    /// frame grid, so that every branch of the curve is drawn.
    fn many_sections() -> Vec<Section> {
        let mut x = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut start = 0.0;
        (0..40)
            .map(|i| {
                let end = start + 3.0 + 30.0 * next();
                let s = Section {
                    start,
                    end,
                    label: ["A", "B", "C"][i % 3].to_string(),
                    energy: round_to(next(), 3),
                    repeat: (next() * 3.0) as u32,
                    confidence: round_to(next(), 3),
                };
                start = end;
                s
            })
            .collect()
    }

    #[test]
    fn anticipation_spans_is_the_bundles_anticipation_to_the_bit() {
        let sections = many_sections();
        let nc = (sections.last().unwrap().end * CFPS) as usize + 3;
        for params in [
            Params::default(),
            Params {
                anticipation_window_s: 5.0,
                anticipation_min_rise: 0.05,
                ..Params::default()
            },
        ] {
            let spans: Vec<AnticipationSpan> = sections
                .iter()
                .map(|s| AnticipationSpan {
                    start: s.start,
                    energy: s.energy,
                    repeat: s.repeat,
                    confidence: s.confidence,
                })
                .collect();
            let a = anticipation(&sections, nc, &params);
            let b = anticipation_spans(&spans, nc, &params);
            assert_eq!(a.len(), nc);
            assert!(a.iter().any(|&v| v > 0.0), "a curve to compare");
            assert!(
                a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()),
                "the two curves differ"
            );
        }
    }
    #[test]
    fn into_chart_matches_to_chart_bit_exact() {
        let bundle = analyze_bundle(&music(18.0));
        bundle.validate().expect("valid");
        let cloned = bundle.to_chart();
        let owned = bundle.into_chart();
        assert_eq!(owned, cloned);
        assert_eq!(
            serde_json::to_vec(&owned).unwrap(),
            serde_json::to_vec(&cloned).unwrap()
        );
    }

    #[test]
    fn validate_reports_exact_error_messages_for_streams_curves_and_basic() {
        let good = analyze_bundle(&music(18.0));
        good.validate().expect("valid");

        let mut b = good.clone();
        b.motion.streams.low.events.push([f64::NAN, 0.5]);
        assert_eq!(
            b.validate().unwrap_err(),
            "streams.low.t is not finite: NaN"
        );

        let mut b = good.clone();
        b.motion.streams.phrase.events.push([1.0, 1.5]);
        assert_eq!(
            b.validate().unwrap_err(),
            "streams.phrase.strength is not between 0 and 1: 1.5"
        );

        let mut b = good.clone();
        b.curves.loudness[3] = 1.2;
        assert_eq!(
            b.validate().unwrap_err(),
            "curves.loudness[3] is not between 0 and 1: 1.2"
        );

        let mut b = good.clone();
        b.curves.swell[2] = f64::INFINITY;
        assert_eq!(
            b.validate().unwrap_err(),
            "curves.swell[2] is not finite: inf"
        );

        let mut b = good.clone();
        b.basic.band_energy_6[0] = 2.0;
        assert_eq!(
            b.validate().unwrap_err(),
            "basic.band_energy_6[0] is not between 0 and 1: 2"
        );

        let mut b = good;
        b.basic.loudness_percentiles_lu[1] = f64::NEG_INFINITY;
        assert_eq!(
            b.validate().unwrap_err(),
            "basic.loudness_percentiles_lu[1] is not finite: -inf"
        );
    }
}

#[cfg(test)]
mod anticipation_window_tests {
    use super::*;

    /// The curve as it was made before the loop was cut down to the ramp: every frame asked.
    fn reference(spans: &[AnticipationSpan], nc: usize, params: &Params) -> Vec<f64> {
        let mut out = vec![0.0_f64; nc];
        for pair in spans.windows(2) {
            let (cur, next) = (&pair[0], &pair[1]);
            let hard = next.energy - cur.energy >= params.anticipation_min_rise
                || (next.repeat >= 1 && next.energy >= params.anticipation_high_energy);
            if !hard {
                continue;
            }
            let b = next.start;
            let ramp_start = (b - params.anticipation_window_s).max(cur.start);
            let peak = next.confidence.clamp(0.0, 1.0);
            if b - ramp_start <= 0.0 || !b.is_finite() || !ramp_start.is_finite() {
                continue;
            }
            for (i, v) in out.iter_mut().enumerate() {
                let t = i as f64 / CFPS;
                if t >= ramp_start && t < b {
                    let ramp = round_to(peak * (t - ramp_start) / (b - ramp_start), 3);
                    *v = v.max(ramp);
                }
            }
        }
        out
    }

    #[test]
    fn the_narrowed_loop_gives_the_same_curve_to_the_bit() {
        let params = Params::default();
        let span = |start: f64, energy: f64, repeat: u32, confidence: f64| AnticipationSpan {
            start,
            energy,
            repeat,
            confidence,
        };
        let sets = [
            vec![
                span(0.0, 0.2, 0, 0.9),
                span(20.0, 0.9, 1, 0.8),
                span(41.37, 0.3, 0, 0.5),
            ],
            vec![span(0.0, 0.1, 0, 0.9), span(0.3, 0.9, 0, 0.7)],
            vec![span(0.0, 0.1, 0, 0.9), span(500.0, 0.9, 0, 0.7)],
            vec![span(0.0, 0.1, 0, 0.9), span(f64::NAN, 0.9, 0, 0.7)],
            vec![span(-5.0, 0.1, 0, 0.9), span(-1.0, 0.9, 0, 0.7)],
        ];
        for spans in &sets {
            for nc in [0, 1, 100, 2000, 5000] {
                let got = anticipation_spans(spans, nc, &params);
                let want = reference(spans, nc, &params);
                assert_eq!(got.len(), want.len());
                for (i, (a, b)) in got.iter().zip(&want).enumerate() {
                    assert_eq!(a.to_bits(), b.to_bits(), "frame {i} of {nc}");
                }
            }
        }
    }
}
