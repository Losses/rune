//! What the lab tells of a song, read from its chart: the tempo and how steady it is, the meter,
//! the dynamics, the drums and the same of each section.
//!
//! Nothing here is decided anew. The playing chart does not run the analyzer's meter tree, and it
//! does not keep the analyzer's tempo, so the tempo is read from the beats (the quarter notes
//! over the time between two beats) and the meter from the chart's meter segments. A meter
//! segment keeps the beats to the bar and the length of a beat in quarter notes, so the meter is
//! written as `beats_per_bar * num` over `4 * den`: 4/4 for quarter-note beats, 7/8 for eighth-note
//! beats, 6/8 for dotted-quarter ones. A 2/1 beat (half notes) reads as `2n/4`, so 2/2 reads as
//! 4/4. Every threshold is one the chart or the signal layer already has: this file has no
//! constant of its own (a test says so).

use std::fmt;

use chart_analyzer::chart::KickRoll;

use super::{Chart, MeterSeg, lifts, silent};
use crate::scene::signals::{LRA_HALF, TEMPO_JND};

/// How steady the song's beat is, as the lab tells it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TempoState {
    /// No beat to tell a tempo by (no beats, or only silent ones).
    #[default]
    Free,
    /// Every section keeps within `TEMPO_JND` of the song's tempo, start to end.
    Steady,
    /// Some section leaves it, or changes tempo within itself by more than `TEMPO_JND`.
    Shifting,
}

/// A meter as written: `beats_per_bar * num` over `4 * den` (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeterLabel {
    pub numerator: u32,
    pub denominator: u32,
}

impl MeterLabel {
    fn of(seg: &MeterSeg) -> Self {
        Self {
            numerator: seg.beats_per_bar * u32::from(seg.beat_quarter_num),
            denominator: 4 * u32::from(seg.beat_quarter_den),
        }
    }
}

impl fmt::Display for MeterLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.numerator, self.denominator)
    }
}

/// A kick roll of the song, as the chart has it (see `chart_analyzer::chart::KickRoll`): a
/// stretch where the low hits run at `k` times the beat grid.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct KickRollFact {
    pub start: f64,
    pub end: f64,
    /// The multiple of the beat, 2 to 4.
    pub k: u8,
    /// `k` times the grid's tempo (hits a minute).
    pub bpm: f64,
    /// The rate measured over the roll (hits a minute).
    pub measured_bpm: f64,
    pub strength: f64,
}

impl From<&KickRoll> for KickRollFact {
    fn from(r: &KickRoll) -> Self {
        Self {
            start: r.start,
            end: r.end,
            k: r.k,
            bpm: r.bpm,
            measured_bpm: r.measured_bpm,
            strength: r.strength,
        }
    }
}

/// One section of the song, read from the chart for the lab. In the order of `Chart::sections()`.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct SectionFacts {
    /// Quarter notes a minute: the duration-weighted median of the beat intervals in the section
    /// that are not silent; `None` for a section with no such interval (a free section).
    pub bpm: Option<f32>,
    /// The tempo of the first and of the last half of the section's intervals that are not
    /// silent, each a median of 8-beat readings (the window `Chart::at` reads, so one beat at an
    /// edge, in a fade, does not decide it); `None` for a free section.
    pub bpm_start: Option<f32>,
    pub bpm_end: Option<f32>,
    /// The section's `feel` in Hz: the loudness-weighted median of its interior heard frames
    /// (trimmed inward from `chart_analyzer::Params::default().feel_win`, falling back to equal
    /// weight and the full section if needed; see `Chart::section_feel_of` and `Chart::finish`);
    /// `None` where it has none.
    pub feel_hz: Option<f32>,
    /// How many beats the scenes count as one in this section: 1, 2 or 3 (see
    /// `Chart::pace_over`). The song's own is [`SongProfile::visual_pace_divisor`].
    pub visual_pace_divisor: u32,
    /// The meter segment that covers most of the section; `None` for a free section.
    pub meter: Option<MeterLabel>,
    /// More than one different meter overlaps the section.
    pub meter_changes: bool,
    /// LU over the song's gate (`section_loudness_lu`); `None` for a chart that did not measure it.
    pub loudness_lu: Option<f32>,
    /// The section's energy, 0 to 1 (always there).
    pub energy: f32,
    /// Mean of the drum-weight curve over the section's frames (the song's weight without a curve).
    pub drums: f32,
    /// `chart::lifts` over the section before, read on `f32` energies as the signal layer does.
    pub lift: bool,
    /// `bpm` is more than `TEMPO_JND` off the song's tempo, or `bpm_start`/`bpm_end` differ by
    /// more.
    pub tempo_shift: bool,
    /// `meter` is not the song's meter, or `meter_changes`.
    pub meter_shift: bool,
    /// The kick roll that covers most of the section, if it covers at least a second of it (half
    /// of a section shorter than two seconds).
    pub roll: Option<KickRollFact>,
}

/// What the lab tells of the whole song, read from its chart.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct SongProfile {
    /// Duration-weighted median over the song's non-silent beat intervals.
    pub bpm: Option<f32>,
    pub tempo_state: TempoState,
    /// `None` when the chart has 0 (it predates it).
    pub tempo_confidence: Option<f32>,
    /// The meter that holds longest; `None` for a song with no beat.
    pub meter: Option<MeterLabel>,
    /// More than one different meter.
    pub meter_variable: bool,
    /// `None` when the chart has 0.
    pub feel_hz: Option<f32>,
    /// `lra / (lra + LRA_HALF)`; `None` when the range was not measured.
    pub dynamics: Option<f32>,
    pub lra_lu: Option<f32>,
    pub drum_weight: f32,
    pub drumless: bool,
    /// How many beats the scenes count as one over most of the song's heard time
    /// (`Chart::visual_pace_divisor`): 2 where the grid's `bpm` is fast but the song feels slow,
    /// so the lab can say that scenes run it at half.
    pub visual_pace_divisor: u32,
    /// Mean of the percussive share over the frames that are not silent; `None` without a curve.
    pub percussive: Option<f32>,
    /// The kick rolls of the song, in order of start.
    pub kick_rolls: Vec<KickRollFact>,
    /// One per `Chart::sections()`, in the same order.
    pub sections: Vec<SectionFacts>,
}

/// The tempo between a beat and the next.
pub(super) struct Interval {
    /// The time of the first beat.
    t: f64,
    seconds: f64,
    bpm: f64,
}

/// The value at which half of the weight is at or under it, of `(value, weight)` pairs.
fn weighted_median(pairs: &mut [(f64, f64)]) -> Option<f64> {
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = pairs.iter().map(|p| p.1).sum();
    if pairs.is_empty() || total <= 0.0 {
        return None;
    }
    let mut seen = 0.0;
    for &(value, weight) in pairs.iter() {
        seen += weight;
        if seen * 2.0 >= total {
            return Some(value);
        }
    }
    pairs.last().map(|p| p.0)
}

pub(super) fn median_of(intervals: &[Interval]) -> Option<f64> {
    let mut pairs: Vec<(f64, f64)> = intervals.iter().map(|i| (i.bpm, i.seconds)).collect();
    weighted_median(&mut pairs)
}

fn median_of_refs(intervals: &[&Interval]) -> Option<f64> {
    let mut pairs: Vec<(f64, f64)> = intervals.iter().map(|i| (i.bpm, i.seconds)).collect();
    weighted_median(&mut pairs)
}

/// The mean of the finite values of `curve` at the frames that `keep` allows, or none where there
/// is none, the curve is empty or its hop is not a step.
fn mean_over(
    curve: &[f64],
    hop: f64,
    (start, end): (f64, f64),
    keep: impl Fn(f64) -> bool,
) -> Option<f64> {
    if !(hop > 0.0 && hop.is_finite()) {
        return None;
    }
    let (mut sum, mut n) = (0.0, 0usize);
    let frames = frames_between(curve.len(), hop, start, end);
    let first = frames.start;
    for (i, &v) in curve[frames].iter().enumerate() {
        if v.is_finite() && keep((first + i) as f64 * hop) {
            sum += v.clamp(0.0, 1.0);
            n += 1;
        }
    }
    (n > 0).then_some(sum / n as f64)
}

/// The frames of a curve of `len` frames a `hop` apart that can lie in `[start, end]`, a little
/// wider than that so that rounding cannot drop one (the caller still tests each by its time): a
/// section reads its own frames, not the whole curve. Empty where either end is not a number.
fn frames_between(len: usize, hop: f64, start: f64, end: f64) -> std::ops::Range<usize> {
    if start.is_nan() || end.is_nan() {
        return 0..0;
    }
    let hi = (((end / hop).ceil() + 2.0).max(0.0) as usize).min(len);
    let lo = (((start / hop).floor() - 1.0).max(0.0) as usize).min(hi);
    lo..hi
}

impl Chart {
    /// The profile of the song for the lab (see [`SongProfile`]).
    pub fn profile(&self) -> SongProfile {
        let intervals = self.beat_intervals();
        let song_bpm = median_of(&intervals);
        let meters = self.meter_time();
        let song_meter = song_bpm.and_then(|_| {
            meters
                .iter()
                .fold(
                    None::<(MeterLabel, f64)>,
                    |best, &(label, seconds)| match best {
                        Some((_, most)) if most >= seconds => best,
                        _ => Some((label, seconds)),
                    },
                )
                .map(|best| best.0)
        });
        let sections: Vec<SectionFacts> = (0..self.sections.len())
            .map(|i| self.section_facts(i, &intervals, song_bpm, song_meter))
            .collect();
        let tempo_state = match song_bpm {
            None => TempoState::Free,
            Some(_) if sections.iter().any(|s| s.tempo_shift) => TempoState::Shifting,
            Some(_) => TempoState::Steady,
        };
        let lra = self.lra;
        let measured = |v: f64| (v.is_finite() && v > 0.0).then_some(v as f32);
        SongProfile {
            bpm: song_bpm.map(|b| b as f32),
            tempo_state,
            tempo_confidence: measured(self.tempo_confidence),
            meter: song_meter,
            meter_variable: song_bpm.is_some() && meters.len() > 1,
            feel_hz: measured(self.song_feel),
            dynamics: measured(lra).map(|_| (lra / (lra + LRA_HALF)) as f32),
            lra_lu: measured(lra),
            drum_weight: self.drum_weight.clamp(0.0, 1.0) as f32,
            drumless: self.drumless(),
            visual_pace_divisor: self.visual_pace_divisor(),
            percussive: mean_over(
                &self.curves.percussive,
                self.curves.hop,
                (f64::NEG_INFINITY, f64::INFINITY),
                |t| !silent(&self.silent_spans, t),
            )
            .map(|p| p as f32),
            kick_rolls: self.kick_rolls.iter().map(KickRollFact::from).collect(),
            sections,
        }
    }

    /// The tempo of each interval between two beats that is not silent (its middle is out of the
    /// silent spans), in the order of the beats.
    pub(super) fn beat_intervals(&self) -> Vec<Interval> {
        let beats = &self.beats;
        let count = beats.len().saturating_sub(1);
        let audible: Vec<bool> = (0..count)
            .map(|i| {
                let (a, b) = (beats[i].t, beats[i + 1].t);
                !silent(&self.silent_spans, (a + b) / 2.0)
            })
            .collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < count {
            if !audible[i] {
                i += 1;
                continue;
            }
            // A run of intervals that are not silent: beats `run_start..=run_end`.
            let run_start = i;
            while i < count && audible[i] {
                i += 1;
            }
            let run_end = i;
            for k in run_start..run_end {
                // The tempo over up to 8 beats around the interval (4 either side: the window
                // `Chart::at` reads; a single beat sits on the analysis frame grid and is too
                // coarse), kept inside the run.
                let lo = k.saturating_sub(4).max(run_start);
                let hi = (k + 4).min(run_end);
                let (Some(q_hi), Some(q_lo)) = (self.quarter_pos.get(hi), self.quarter_pos.get(lo))
                else {
                    continue;
                };
                let bpm = 60.0 * (q_hi - q_lo) / (beats[hi].t - beats[lo].t).max(1e-3);
                if bpm.is_finite() && bpm > 0.0 {
                    out.push(Interval {
                        t: beats[k].t,
                        seconds: (beats[k + 1].t - beats[k].t).max(1e-3),
                        bpm,
                    });
                }
            }
        }
        out
    }

    /// The seconds the song spends in each different meter, in the order they first come.
    fn meter_time(&self) -> Vec<(MeterLabel, f64)> {
        let mut time: Vec<(MeterLabel, f64)> = Vec::new();
        for seg in &self.meter_segments {
            let label = MeterLabel::of(seg);
            let seconds = (seg.end - seg.start).max(0.0);
            if seconds <= 0.0 {
                continue;
            }
            match time.iter_mut().find(|(l, _)| *l == label) {
                Some(entry) => entry.1 += seconds,
                None => time.push((label, seconds)),
            }
        }
        time
    }

    fn section_facts(
        &self,
        i: usize,
        intervals: &[Interval],
        song_bpm: Option<f64>,
        song_meter: Option<MeterLabel>,
    ) -> SectionFacts {
        let s = &self.sections[i];
        let last = i + 1 == self.sections.len();
        let within = |t: f64| t >= s.start && (t < s.end || (last && t <= s.end));
        let energy = |s: &super::Section| f64::from(s.energy as f32);
        let mut facts = SectionFacts {
            energy: s.energy as f32,
            drums: self.section_drums(s.start, s.end, last),
            lift: i > 0 && lifts(energy(&self.sections[i - 1]), energy(s)),
            loudness_lu: if self.section_loudness_lu.iter().all(|&v| v == 0.0) {
                None
            } else {
                self.section_loudness_lu
                    .get(i)
                    .copied()
                    .filter(|v| v.is_finite())
                    .map(|v| v as f32)
            },
            roll: self.section_roll(s.start, s.end),
            feel_hz: self
                .section_feel
                .get(i)
                .filter(|&&v| v > 0.0)
                .map(|&v| v as f32),
            visual_pace_divisor: self.pace_over(s.start, s.end, last),
            ..SectionFacts::default()
        };
        // A song with a tempo has a meter in every section, also in one too short or too quiet
        // to read a tempo from: such a section is not free.
        if song_bpm.is_some() {
            let (meter, changes) = self.section_meter(s.start, s.end);
            facts.meter = meter;
            facts.meter_changes = changes;
            facts.meter_shift = changes || meter != song_meter;
        }
        let inside: Vec<&Interval> = intervals.iter().filter(|iv| within(iv.t)).collect();
        let (Some(bpm), Some(song)) = (median_of_refs(&inside), song_bpm) else {
            return facts;
        };
        facts.bpm = Some(bpm as f32);
        // The tempo of the first half of the section's intervals and of the last half (each an
        // 8-beat reading, so one beat at an edge, in a fade, does not decide it).
        let (start_bpm, end_bpm) = if inside.len() < 2 {
            (Some(bpm), Some(bpm))
        } else {
            let half = |part: &[&Interval]| {
                let mut pairs: Vec<(f64, f64)> =
                    part.iter().map(|iv| (iv.bpm, iv.seconds)).collect();
                weighted_median(&mut pairs)
            };
            let mid = inside.len() / 2;
            (half(&inside[..mid]), half(&inside[mid..]))
        };
        facts.bpm_start = start_bpm.map(|b| b as f32);
        facts.bpm_end = end_bpm.map(|b| b as f32);
        let drift = match (start_bpm, end_bpm) {
            (Some(a), Some(b)) => (b - a).abs() > TEMPO_JND * song,
            _ => false,
        };
        facts.tempo_shift = (bpm - song).abs() > TEMPO_JND * song || drift;
        facts
    }

    /// The tempo of section `i` (quarter notes a minute): the duration-weighted median of the
    /// `intervals` in it, as [`SectionFacts::bpm`] tells it; `None` for a section with none.
    pub(super) fn section_bpm(&self, i: usize, intervals: &[Interval]) -> Option<f64> {
        let s = self.sections.get(i)?;
        let last = i + 1 == self.sections.len();
        if s.start.is_nan() || s.end.is_nan() {
            return None;
        }
        // The intervals are in the order of the beats: the section's are one run of them.
        let lo = intervals.partition_point(|iv| iv.t < s.start);
        let hi = lo + intervals[lo..].partition_point(|iv| iv.t < s.end || (last && iv.t <= s.end));
        let inside: Vec<&Interval> = intervals[lo..hi].iter().collect();
        median_of_refs(&inside)
    }

    /// The `feel` (Hz) of section `i`: the loudness-weighted median of its interior heard frames
    /// (trimmed inward from `chart_analyzer::Params::default().feel_win` so a centered Hann window
    /// leaks less across section boundaries). Loudness weights are clamped to `[0, 1]` when the
    /// loudness curve aligns with `feel`; if no frame has positive loudness, every kept frame
    /// weighs 1. Falls back to the full section `[s.start, s.end]` when the trimmed span has no
    /// valid frame.
    pub(super) fn section_feel_of(&self, i: usize) -> Option<f64> {
        let feel_win = self.feel_win();
        let s = self.sections.get(i)?;
        let last = i + 1 == self.sections.len();
        let c = &self.curves;
        if !(c.hop > 0.0 && c.hop.is_finite())
            || c.feel.is_empty()
            || !s.start.is_finite()
            || !s.end.is_finite()
        {
            return None;
        }
        let dur = (s.end - s.start).max(0.0);
        let margin = (0.5 * feel_win).min(((dur - feel_win) * 0.5).max(0.0));
        let (ta, tb) = if s.end - margin > s.start + margin {
            (s.start + margin, s.end - margin)
        } else {
            (s.start, s.end)
        };
        let has_loudness = c.loudness.len() == c.feel.len();
        let sample = |x0: f64, x1: f64| {
            let frames = frames_between(c.feel.len(), c.hop, x0, x1);
            let first = frames.start;
            let mut weighted = Vec::new();
            let mut unweighted = Vec::new();
            for (k, &v) in c.feel[frames].iter().enumerate() {
                let t = (first + k) as f64 * c.hop;
                let inside = t >= x0 && (t < x1 || (last && x1 == s.end && t <= x1));
                if inside && v.is_finite() && v > 0.0 && !silent(&self.silent_spans, t) {
                    unweighted.push((v, 1.0));
                    if has_loudness {
                        let l = c.loudness[first + k];
                        if l.is_finite() && l > 0.0 {
                            weighted.push((v, l.clamp(0.0, 1.0)));
                        }
                    }
                }
            }
            if !weighted.is_empty() {
                weighted_median(&mut weighted)
            } else {
                weighted_median(&mut unweighted)
            }
        };
        sample(ta, tb).or_else(|| {
            ((ta, tb) != (s.start, s.end))
                .then(|| sample(s.start, s.end))
                .flatten()
        })
    }

    /// How many beats the scenes count as one over the beats between `start` and `end` (`end` is
    /// in the range where `last`): each interval between two beats that is heard votes with its
    /// length for the divisor of its bar. More than half of the heard time at a divisor of more
    /// than 1 gives the one with most time (2 where they tie); else 1.
    pub(super) fn pace_over(&self, start: f64, end: f64, last: bool) -> u32 {
        let beats = &self.beats;
        let (mut total, mut slow) = (0.0, 0.0);
        let mut by = [0.0f64; 2];
        if start.is_nan() || end.is_nan() {
            return 1;
        }
        // The beats are in order: those between `start` and `end` are one run of them.
        let lo = beats.partition_point(|b| b.t < start);
        let hi = lo + beats[lo..].partition_point(|b| b.t < end || (last && b.t <= end));
        for k in lo..hi.min(beats.len().saturating_sub(1)) {
            let t = beats[k].t;
            if !(t >= start && (t < end || (last && t <= end))) {
                continue;
            }
            let next = beats[k + 1].t;
            if silent(&self.silent_spans, (t + next) / 2.0) {
                continue;
            }
            let weight = next - t;
            total += weight;
            let gear = self.beat_slow.get(k).copied().unwrap_or(false);
            match super::seg_divisor(self.meter_at(t).beats_per_bar, gear) {
                2 => by[0] += weight,
                3 => by[1] += weight,
                _ => continue,
            }
            slow += weight;
        }
        if total > 0.0 && 2.0 * slow > total {
            if by[1] > by[0] { 3 } else { 2 }
        } else {
            1
        }
    }

    /// The kick roll that overlaps `[start, end)` most, if it overlaps at least two ramps of it
    /// (a second: the time the roll takes to be felt, `ROLL_RAMP` each way), or half of a section
    /// shorter than that, so that a roll's edge that spills over a section line marks no neighbour.
    fn section_roll(&self, start: f64, end: f64) -> Option<KickRollFact> {
        let mut best: Option<(&KickRoll, f64)> = None;
        for roll in &self.kick_rolls {
            let overlap = end.min(roll.end) - start.max(roll.start);
            if overlap > best.map_or(0.0, |b| b.1) {
                best = Some((roll, overlap));
            }
        }
        best.filter(|&(_, overlap)| overlap >= (2.0 * super::ROLL_RAMP).min(0.5 * (end - start)))
            .map(|(roll, _)| roll.into())
    }

    /// The meter that covers most of `[start, end)`, and whether more than one different meter
    /// overlaps it.
    fn section_meter(&self, start: f64, end: f64) -> (Option<MeterLabel>, bool) {
        let mut time: Vec<(MeterLabel, f64)> = Vec::new();
        for seg in &self.meter_segments {
            let overlap = end.min(seg.end) - start.max(seg.start);
            if overlap <= 0.0 {
                continue;
            }
            let label = MeterLabel::of(seg);
            match time.iter_mut().find(|(l, _)| *l == label) {
                Some(entry) => entry.1 += overlap,
                None => time.push((label, overlap)),
            }
        }
        let best = time
            .iter()
            .fold(None::<(MeterLabel, f64)>, |best, &t| match best {
                Some((_, most)) if most >= t.1 => best,
                _ => Some(t),
            });
        (best.map(|b| b.0), time.len() > 1)
    }

    /// The mean of the drum-weight curve over the frames of `[start, end)` (closed for the last
    /// section), or the song's weight where the curve cannot tell.
    pub(super) fn section_drums(&self, start: f64, end: f64, last: bool) -> f32 {
        let c = &self.curves;
        mean_over(&c.drum_weight, c.hop, (start, end), |t| {
            t >= start && (t < end || (last && t <= end))
        })
        .unwrap_or_else(|| self.drum_weight.clamp(0.0, 1.0)) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::fixtures;

    /// A quiet section, a high one and a quiet one, at 120 bpm.
    const SECTIONS: [(f64, f64, f64); 3] =
        [(0.0, 30.0, 0.2), (30.0, 70.0, 0.9), (70.0, 100.0, 0.3)];

    fn chart_with_beats(times: &[f64]) -> Chart {
        let mut json: serde_json::Value =
            serde_json::from_str(&fixtures::chart_json(&SECTIONS)).unwrap();
        json["beats"] = times
            .iter()
            .enumerate()
            .map(|(i, t)| serde_json::json!({"t": t, "bar": i / 4, "pos": i % 4, "strength": 1, "confidence": 0.9}))
            .collect();
        Chart::from_analysis(serde_json::from_value(json).unwrap())
    }

    /// Beats from 0 to 100 s, `gap(t)` seconds after the one at `t`.
    fn grid(gap: impl Fn(f64) -> f64) -> Vec<f64> {
        let mut times = Vec::new();
        let mut t = 0.0;
        while t < 100.0 {
            times.push(t);
            t += gap(t);
        }
        times
    }

    #[test]
    fn a_steady_chart_reads_its_tempo_and_meter_steady() {
        let p = fixtures::chart(&SECTIONS).profile();
        assert!((p.bpm.unwrap() - 120.0).abs() < 0.01);
        assert_eq!(p.meter.unwrap().to_string(), "4/4");
        assert!(!p.meter_variable);
        assert_eq!(p.tempo_state, TempoState::Steady);
        assert_eq!(p.sections.len(), 3);
        for s in &p.sections {
            assert!(!s.tempo_shift && !s.meter_shift && !s.meter_changes);
            assert_eq!(s.meter.unwrap().to_string(), "4/4");
            assert!((s.bpm.unwrap() - 120.0).abs() < 0.01);
        }
    }

    #[test]
    fn a_chart_without_beats_reads_free() {
        let p = chart_with_beats(&[]).profile();
        assert_eq!(p.bpm, None);
        assert_eq!(p.tempo_state, TempoState::Free);
        assert_eq!(p.meter, None);
        assert!(!p.meter_variable);
        for s in &p.sections {
            assert_eq!(
                (s.bpm, s.bpm_start, s.bpm_end, s.meter),
                (None, None, None, None)
            );
            assert!(!s.tempo_shift && !s.meter_shift && !s.meter_changes);
        }
    }

    #[test]
    fn a_tempo_ramp_shifts_the_section_it_is_in() {
        // Section B speeds up from 120 to 150 bpm and back down; A and C keep 120.
        let chart = chart_with_beats(&grid(|t| {
            if (30.0..70.0).contains(&t) {
                let half = (t - 30.0).min(70.0 - t) / 20.0;
                0.5 - 0.1 * half
            } else {
                0.5
            }
        }));
        let p = chart.profile();
        assert_eq!(p.tempo_state, TempoState::Shifting);
        assert!(!p.sections[0].tempo_shift);
        assert!(p.sections[1].tempo_shift);
        assert!(!p.sections[2].tempo_shift);
    }

    #[test]
    fn meter_labels_follow_the_beat_length() {
        let seg = |beats_per_bar, num, den| MeterSeg {
            start: 0.0,
            end: 1.0,
            beats_per_bar,
            beat_quarter_num: num,
            beat_quarter_den: den,
            confidence: 1.0,
        };
        for ((bars, num, den), want) in [
            ((4, 1, 1), "4/4"),
            ((7, 1, 2), "7/8"),
            ((5, 1, 2), "5/8"),
            ((2, 3, 2), "6/8"),
            ((3, 3, 2), "9/8"),
            ((4, 3, 2), "12/8"),
        ] {
            assert_eq!(MeterLabel::of(&seg(bars, num, den)).to_string(), want);
        }
    }

    #[test]
    fn an_odd_meter_chart_labels_its_sections() {
        let mut chart = fixtures::chart(&SECTIONS);
        let seg = |start, end, beats_per_bar, den| MeterSeg {
            start,
            end,
            beats_per_bar,
            beat_quarter_num: 1,
            beat_quarter_den: den,
            confidence: 1.0,
        };
        chart.meter_segments = vec![seg(0.0, 70.0, 4, 1), seg(70.0, 100.0, 7, 2)];
        let p = chart.finish().profile();
        assert_eq!(p.meter.unwrap().to_string(), "4/4");
        assert!(p.meter_variable);
        assert!(!p.sections[1].meter_shift);
        assert!(p.sections[2].meter_shift);
        assert_eq!(p.sections[2].meter.unwrap().to_string(), "7/8");
        assert!(!p.sections[2].meter_changes);
    }

    #[test]
    fn a_section_over_two_meters_changes_meter() {
        let mut chart = fixtures::chart(&SECTIONS);
        let seg = |start, end, beats_per_bar| MeterSeg {
            start,
            end,
            beats_per_bar,
            beat_quarter_num: 1,
            beat_quarter_den: 1,
            confidence: 1.0,
        };
        chart.meter_segments = vec![seg(0.0, 50.0, 4), seg(50.0, 100.0, 3)];
        let p = chart.finish().profile();
        assert!(p.sections[1].meter_changes && p.sections[1].meter_shift);
    }

    #[test]
    fn lifts_are_the_signal_layers_lifts() {
        let energies = [0.2, 0.9, 0.3];
        let p = fixtures::chart(&SECTIONS).profile();
        let lifted: Vec<bool> = p.sections.iter().map(|s| s.lift).collect();
        assert_eq!(lifted, [false, true, false]);
        for i in 1..energies.len() {
            assert_eq!(
                p.sections[i].lift,
                lifts(
                    f64::from(energies[i - 1] as f32),
                    f64::from(energies[i] as f32)
                )
            );
        }
    }

    #[test]
    fn a_drumless_chart_reads_drumless() {
        let p = crate::test_songs::drumless_chart().profile();
        assert!(p.drumless);
        assert!(!p.sections.is_empty());
        for s in &p.sections {
            assert!(f64::from(s.drums) < crate::chart::DRUMLESS_BELOW);
        }
    }

    #[test]
    fn a_legacy_chart_has_no_section_loudness() {
        let mut chart = fixtures::chart(&SECTIONS);
        chart.section_loudness_lu = vec![0.0; 3];
        chart.lra = 7.2;
        let p = chart.profile();
        assert!(p.sections.iter().all(|s| s.loudness_lu.is_none()));
        let want = 7.2 / (7.2 + LRA_HALF);
        assert!((f64::from(p.dynamics.unwrap()) - want).abs() < 1e-6);
        assert_eq!(p.lra_lu, Some(7.2));
        let mut chart = fixtures::chart(&SECTIONS);
        chart.section_loudness_lu = vec![0.0, 4.5];
        let p = chart.profile();
        assert_eq!(p.sections[1].loudness_lu, Some(4.5));
        assert_eq!(p.sections[2].loudness_lu, None);
        assert_eq!(p.dynamics, None);
    }

    #[test]
    fn a_silent_section_of_a_song_with_a_tempo_keeps_its_meter() {
        let mut chart = chart_with_beats(&grid(|_| 0.5));
        chart.silent_spans = vec![[30.0, 70.0]];
        let p = chart.profile();
        assert!(p.bpm.is_some());
        let silent = &p.sections[1];
        assert_eq!(silent.bpm, None);
        assert_eq!(silent.meter, p.meter);
        assert!(!silent.meter_shift);
    }

    #[test]
    fn silent_beats_do_not_count() {
        // Section A: 120 bpm for 10 s, then 60 bpm for 20 s that is silent.
        let times = grid(|t| if (10.0..30.0).contains(&t) { 1.0 } else { 0.5 });
        let mut chart = chart_with_beats(&times);
        // Read over 8 beats, the beats next to the change at 10 s blend the two tempos (60 bpm
        // for the 20 s after it, 120 before); the duration-weighted median of the section is
        // 64, exactly. With the 60 bpm beats silent (below) only the 120 bpm ones count.
        assert!((chart.profile().sections[0].bpm.unwrap() - 64.0).abs() < 0.01);
        chart.silent_spans = vec![[10.0, 30.0]];
        let p = chart.profile();
        assert!((p.sections[0].bpm.unwrap() - 120.0).abs() < 0.01);
        assert!((p.bpm.unwrap() - 120.0).abs() < 0.01);
    }

    #[test]
    fn a_curve_without_a_step_leaves_the_song_values() {
        let mut chart = fixtures::chart(&SECTIONS);
        chart.curves.hop = 0.0;
        chart.drum_weight = 0.8;
        let p = chart.profile();
        assert_eq!(p.percussive, None);
        assert!(p.sections.iter().all(|s| (s.drums - 0.8).abs() < 1e-6));
        chart.curves.hop = f64::NAN;
        assert_eq!(chart.profile().percussive, None);
    }

    #[test]
    fn frame_quantised_168_bpm_beats_do_not_snap_to_167() {
        // Beats on the analysis frame grid, as the chart has them.
        let frame = 220.0 / 22050.0;
        let times: Vec<f64> = (0..)
            .map(|k| (f64::from(k) * 60.0 / 168.0 / frame).round() * frame)
            .take_while(|&t| t < 100.0)
            .collect();
        let p = chart_with_beats(&times).profile();
        assert_eq!(p.bpm.unwrap().round(), 168.0);
        assert_eq!(p.sections[0].bpm.unwrap().round(), 168.0);
    }

    #[test]
    fn a_jitter_of_one_beat_at_a_section_edge_is_no_shift() {
        // 120 bpm throughout, but the first and the last beat of section B sit 0.15 s off.
        let mut times = grid(|_| 0.5);
        for edge in [30.0, 69.5] {
            let i = times.iter().position(|&t| (t - edge).abs() < 1e-9).unwrap();
            times[i] += 0.15;
        }
        let p = chart_with_beats(&times).profile();
        assert!(!p.sections[1].tempo_shift);
        assert_eq!(p.tempo_state, TempoState::Steady);
    }

    fn roll(start: f64, end: f64) -> KickRoll {
        KickRoll {
            start,
            end,
            k: 4,
            bpm: 667.0,
            measured_bpm: 660.0,
            strength: 0.8,
        }
    }

    #[test]
    fn a_section_with_a_second_of_a_roll_has_it_and_one_barely_in_it_has_none() {
        let mut chart = fixtures::chart(&SECTIONS);
        // Section B is [30, 70), 40 s: a roll over 1 s of it marks it, also far under half.
        chart.kick_rolls = vec![roll(25.0, 50.0)];
        let p = chart.profile();
        let fact = p.sections[1].roll.as_ref().expect("20 of 40 s");
        assert_eq!((fact.start, fact.end, fact.k), (25.0, 50.0, 4));
        assert!(p.sections[0].roll.is_some(), "5 of 30 s");
        assert_eq!(p.sections[2].roll, None);
        chart.kick_rolls = vec![roll(68.5, 80.0)];
        assert!(chart.profile().sections[1].roll.is_some(), "1.5 of 40 s");
        chart.kick_rolls = vec![roll(69.0, 80.0)];
        assert!(chart.profile().sections[1].roll.is_some(), "1 of 40 s");
        // A roll's edge that spills over the line by under a second marks nothing.
        chart.kick_rolls = vec![roll(69.1, 80.0)];
        assert_eq!(chart.profile().sections[1].roll, None, "0.9 of 40 s");
        chart.kick_rolls = vec![roll(10.0, 30.1)];
        assert_eq!(chart.profile().sections[1].roll, None, "0.1 of 40 s");
    }

    #[test]
    fn a_section_under_two_seconds_needs_half_of_it_in_a_roll() {
        let mut chart = fixtures::chart(&[(0.0, 30.0, 0.2), (30.0, 31.0, 0.5), (31.0, 70.0, 0.3)]);
        chart.kick_rolls = vec![roll(30.5, 40.0)];
        assert!(chart.profile().sections[1].roll.is_some(), "0.5 of 1 s");
        chart.kick_rolls = vec![roll(30.6, 40.0)];
        assert_eq!(chart.profile().sections[1].roll, None, "0.4 of 1 s");
    }

    #[test]
    fn the_roll_with_the_largest_overlap_is_the_sections() {
        let mut chart = fixtures::chart(&SECTIONS);
        let mut long = roll(45.0, 70.0);
        long.k = 3;
        chart.kick_rolls = vec![roll(30.0, 40.0), long];
        let p = chart.profile();
        assert_eq!(p.sections[1].roll.as_ref().map(|r| r.k), Some(3));
    }

    #[test]
    fn a_silent_section_inside_a_roll_still_has_it() {
        // No beat intervals in the section: `section_facts` returns early, the roll is there.
        let mut chart = chart_with_beats(&grid(|_| 0.5));
        chart.silent_spans = vec![[30.0, 70.0]];
        chart.kick_rolls = vec![roll(30.0, 70.0)];
        let p = chart.profile();
        assert_eq!(p.sections[1].bpm, None);
        assert!(p.sections[1].roll.is_some());
    }

    #[test]
    fn a_chart_without_rolls_has_none_and_the_profile_carries_the_rolls() {
        let p = fixtures::chart(&SECTIONS).profile();
        assert!(p.kick_rolls.is_empty());
        assert!(p.sections.iter().all(|s| s.roll.is_none()));
        let mut chart = fixtures::chart(&SECTIONS);
        chart.kick_rolls = vec![roll(1.0, 5.0), roll(40.0, 60.0)];
        let p = chart.profile();
        assert_eq!(p.kick_rolls.len(), 2);
        assert_eq!(p.kick_rolls[1], KickRollFact::from(&roll(40.0, 60.0)));
    }

    #[test]
    fn the_feel_of_a_section_is_the_median_of_its_heard_frames() {
        let mut chart = fixtures::chart(&SECTIONS);
        chart.curves.hop = 0.5;
        chart.curves.feel = vec![3.1; 201];
        let chart = chart.finish();
        for i in 0..3 {
            let v = chart.section_feel_of(i).unwrap();
            assert_eq!(v.to_bits(), 3.1f64.to_bits(), "{i}");
            assert_eq!(chart.section_feel[i].to_bits(), 3.1f64.to_bits());
        }
        // Silent frames, zeros and values that are not numbers do not count.
        let mut chart = fixtures::chart(&SECTIONS);
        chart.curves.hop = 0.5;
        let mut feel = vec![3.1; 201];
        for (k, v) in feel.iter_mut().enumerate() {
            let t = k as f64 * 0.5;
            if (40.0..50.0).contains(&t) {
                *v = 99.0;
            } else if k % 7 == 0 && (30.0..70.0).contains(&t) {
                *v = [f64::NAN, 0.0, -1.0, f64::INFINITY][k / 7 % 4];
            }
        }
        chart.curves.feel = feel;
        chart.silent_spans = vec![[40.0, 50.0]];
        let chart = chart.finish();
        assert_eq!(chart.section_feel_of(1), Some(3.1));
        // Where it has no frame: none, 0, and no fact.
        let mut none = chart.clone();
        none.silent_spans = vec![[30.0, 70.0]];
        let none = none.finish();
        assert_eq!(none.section_feel_of(1), None);
        assert_eq!(none.section_feel[1], 0.0);
        let p = none.profile();
        assert_eq!(p.sections[0].feel_hz, Some(3.1));
        assert_eq!(p.sections[1].feel_hz, None);
        // No hop, no curve.
        let mut flat = chart.clone();
        flat.curves.hop = 0.0;
        assert_eq!(flat.section_feel_of(0), None);
        let mut bare = chart.clone();
        bare.curves.feel.clear();
        assert_eq!(bare.section_feel_of(0), None);
        // The middle of an uneven set is a value of the curve.
        let mut chart = fixtures::chart(&SECTIONS);
        chart.curves.hop = 0.5;
        chart.curves.feel = (0..201).map(|k| 1.0 + f64::from(k % 5)).collect();
        assert_eq!(chart.finish().section_feel_of(0), Some(3.0));
    }

    #[test]
    fn sections_carry_their_gear_and_the_song_its_majority() {
        use crate::chart::tests::geared;
        let divisors = |chart: &Chart| -> (u32, Vec<u32>) {
            let p = chart.profile();
            (
                p.visual_pace_divisor,
                p.sections.iter().map(|s| s.visual_pace_divisor).collect(),
            )
        };
        // A slow third of the song: the song is shown whole, the intro in halves.
        let sections = [(0.0, 26.0, 0.5), (26.0, 78.0, 0.9)];
        let chart = geared(&sections, &[1.5, 5.5], 170.0, 4.8, 1.0, 4);
        assert_eq!(divisors(&chart), (1, vec![2, 1]));
        // Two thirds slow: the song is halved.
        let sections = [(0.0, 40.0, 0.5), (40.0, 60.0, 0.9)];
        let chart = geared(&sections, &[1.5, 5.5], 170.0, 4.8, 1.0, 4);
        assert_eq!(divisors(&chart), (2, vec![2, 1]));
        // Three beats to the bar are one beat a bar.
        let chart = geared(&sections, &[2.6, 2.6], 170.0, 2.6, 1.0, 3);
        assert_eq!(divisors(&chart), (3, vec![3, 3]));
        // A section with no beat has its feel and its divisor all the same.
        let mut chart = geared(&sections, &[1.5, 5.5], 170.0, 4.8, 1.0, 4);
        chart.beats.retain(|b| b.t < 30.0);
        let chart = chart.finish();
        let p = chart.profile();
        assert_eq!(p.sections[1].bpm, None);
        assert_eq!(p.sections[1].feel_hz, Some(5.5));
        assert_eq!(p.sections[1].visual_pace_divisor, 1);
        assert_eq!(p.sections[0].feel_hz, Some(1.5));
    }

    #[test]
    fn section_feel_trims_interior_weights_by_loudness_and_falls_back() {
        // Section [0, 20): 4 s edges carry bleed (9.0 Hz) from a loud neighbour; interior [4, 16)
        // is 3.0 Hz, so trimming rejects the edges. Give the edges higher loudness than the
        // interior so removing interior trimming would pick 9.0 Hz instead of 3.0 Hz.
        let mut chart = fixtures::chart(&[(0.0, 20.0, 0.5)]);
        chart.curves.hop = 0.5;
        chart.curves.feel = (0..=40)
            .map(|k| {
                let t = k as f64 * 0.5;
                if !(4.0..16.0).contains(&t) { 9.0 } else { 3.0 }
            })
            .collect();
        chart.curves.loudness = (0..=40)
            .map(|k| {
                let t = k as f64 * 0.5;
                if !(4.0..16.0).contains(&t) { 1.0 } else { 0.2 }
            })
            .collect();
        assert_eq!(chart.finish().section_feel_of(0), Some(3.0));

        // Loudness weighting picks the loud core (2.0 Hz) over a longer quiet tail (8.0 Hz).
        let mut chart = fixtures::chart(&[(0.0, 20.0, 0.5)]);
        chart.curves.hop = 0.5;
        chart.curves.feel = (0..=40).map(|k| if k < 16 { 2.0 } else { 8.0 }).collect();
        chart.curves.loudness = (0..=40).map(|k| if k < 16 { 1e9 } else { 0.01 }).collect();
        assert_eq!(chart.finish().section_feel_of(0), Some(2.0));

        // Single-frame feel curve falls back to the full section.
        let mut chart = fixtures::chart(&[(0.0, 20.0, 0.5)]);
        chart.curves.hop = 0.5;
        chart.curves.feel = vec![4.2];
        chart.curves.loudness = vec![0.5];
        assert_eq!(chart.finish().section_feel_of(0), Some(4.2));
    }

    #[test]
    fn profile_declares_no_constant() {
        let source = include_str!("profile.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        assert!(!code.contains(concat!("co", "nst ")));
    }
}
