//! Charts: what an analysis of the whole song found, looked up at the song time of each frame.
//!
//! A chart is what the chart analyzer (`chart_analyzer`) finds in one audio file (beats, bars,
//! sections, onset streams, the leading stream and loudness curves; every level is relative to
//! the song). The visualizer analyses the file that plays itself, in the background
//! ([`ChartFollower`]); until the chart is ready the live onset tracker drives the scenes (with no beat). With a
//! chart the scenes know what is coming: the next section, the next downbeat. A streamed track
//! has no file here: its player's download of it is analysed once all of it is there
//! ([`WholeAudio`]).

use std::f64::consts::LN_2;
use std::fmt;
use std::path::PathBuf;
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
        mpsc::{Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use chart_analyzer::MediaSource;
use chart_analyzer::chart::{Beat, Curves, KickRoll};
use chart_analyzer::decode::Cancelled;
use chart_analyzer::{AnticipationSpan, anticipation_spans};
use fsio::FsIo;
use log::{info, warn};
use serde::{Deserialize, Serialize};

use crate::rhythm::Rhythm;
use bincode::config;
use bincode::serde as bincode_serde;

/// The most bytes a decoded chart (or its meter tree) may claim: a chart of a long song is well
/// under 1 MiB, and a length prefix read from the feed must not make the decoder allocate more.
const MAX_CHART_BYTES: usize = 16 * 1024 * 1024;

/// The bincode configuration of the feed layout, bounded by [`MAX_CHART_BYTES`].
fn feed_config()
-> config::Configuration<config::LittleEndian, config::Varint, config::Limit<MAX_CHART_BYTES>> {
    config::standard().with_limit::<MAX_CHART_BYTES>()
}

/// The streams, in the order of [`ChartState::events`]; a lead of `i + 1` is stream `i`.
const STREAMS: [&str; 5] = ["low", "mid", "high", "harmonic", "phrase"];
/// How fast an onset fades in [`ChartState::events`], per stream (seconds).
const EVENT_DECAY: [f64; 5] = [0.12, 0.12, 0.08, 0.15, 0.6];

/// A song time that differs from the shown one by more than this is a seek: jump to it.
const SEEK_THRESHOLD: f64 = 0.3;
/// Share of the gap to the reported song time closed per 1/60 s, the same per second at any frame
/// rate (a time constant of about 0.158 s), which smooths the 100 ms steps of the reports.
const CLOCK_PULL: f64 = 0.1;
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Section {
    start: f64,
    end: f64,
    /// 0 for the label "A", 1 for "B" and so on.
    label: f64,
    energy: f64,
    repeat: f64,
    confidence: f64,
    /// Where the section's energy ranks in the song, 0 to 1: the share of the song's time in
    /// quieter sections (half of that in sections as loud).
    rank: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Lead {
    start: f64,
    end: f64,
    /// 0 for none, else 1 + the index of the stream in [`STREAMS`].
    stream: f64,
}

/// How much of a section's level is its rank in the song rather than its loudness: half, so a song
/// loud throughout has more high sections than a quiet one, and every song has some.
const LEVEL_RANK: f64 = 0.5;

/// How high a section is in the song, 0 to 1: half its energy, half its rank (`MusicValues::level`
/// is this for the section playing, and the director's tiers cut it by `director.cadence`).
pub fn section_level(energy: f64, rank: f64) -> f64 {
    ((1.0 - LEVEL_RANK) * energy + LEVEL_RANK * rank).clamp(0.0, 1.0)
}

/// One section of the song as the director learns it ahead of time (`ChartState::song`): where it
/// lies and how high it is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SongSection {
    /// Song seconds.
    pub start: f32,
    pub end: f32,
    /// How high the section is in the song, as [`section_level`] makes it.
    pub level: f32,
}

/// The section of the song that is the last chance of something the song is promised (a shot or a
/// look that says `at_least_once`): the last section that `suits` it and that `fits` (a section
/// by its place, for the one that asks to say whether the change can be made there), or, where no
/// section does both, the song's highest section that fits (by level, the last of equals). None
/// where no section fits. Shots and looks share it, so the two promises read the song the same
/// way.
pub fn last_chance(
    song: &[SongSection],
    suits: impl Fn(&SongSection) -> bool,
    fits: impl Fn(usize) -> bool,
) -> Option<usize> {
    (0..song.len())
        .rev()
        .find(|&i| suits(&song[i]) && fits(i))
        .or_else(|| {
            (0..song.len())
                .filter(|&i| fits(i))
                .max_by(|&a, &b| song[a].level.total_cmp(&song[b].level).then(a.cmp(&b)))
        })
}

/// A non-empty section with a positive `feel` (filled from its nearest positive neighbour), kept in
/// log-Hz for `C^1`-continuous boundary smoothing.
#[derive(Debug, Clone, Copy)]
struct SmoothSection {
    start: f64,
    end: f64,
    ln_feel: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "ChartWire")]
pub struct Chart {
    beats: Vec<Beat>,
    beats_per_bar: f64,
    meter_confidence: f64,
    sections: Vec<Section>,
    /// The sections as the director learns them ahead (`ChartState::song`), made once.
    song: Arc<[SongSection]>,
    /// `(time, strength)` per stream, in the order of [`STREAMS`].
    streams: [Vec<(f64, f64)>; 5],
    lead: Vec<Lead>,
    curves: CurvesWire,
    song_feel: f64,
    /// How sure the analysis is of the tempo, 0 to 1.
    tempo_confidence: f64,
    /// The scene's motion speed is `bpm * 2^motion_octave` (see `Tempo::motion_octave` of the
    /// analyzer); 0 where the grid and the motion are the same.
    motion_octave: i32,
    /// How much the song sounds like it has drums, 0 to 1; 1 where it was not measured.
    drum_weight: f64,
    /// The song's loudness range in LU (see `chart_analyzer::chart::Chart::lra`); 0 where it was
    /// not measured.
    lra: f64,
    /// The meters the song passes through, in order and with no gap (version 3 of the feed
    /// layout; a chart of an older version has one segment of quarter-note beats).
    meter_segments: Vec<MeterSeg>,
    /// How much the next section's start is being announced, 0 to 1, a value for each frame of
    /// the loudness curve (version 4 of the feed layout; a chart of an older one, or of an
    /// analysis with no bundle, has it made from its sections, see [`Chart::finish`]). Empty only
    /// for a chart with no curves.
    anticipation: Vec<f64>,
    /// For each section, how far its loudness is over the song's gate, in LU (version 5 of the
    /// feed layout; a chart of an older one has 0 for each: nothing reads it yet, a cue lift that
    /// reads it is deferred): what a lift is read from.
    section_loudness_lu: Vec<f64>,
    /// The loudness (on the scale of `curves.loudness`) from which the music counts as fully
    /// heard (version 5; of an older chart, the 10th percentile of its curve above 0).
    loudness_p10: f64,
    /// The spans `[start, end)` (s) where the S-weighted power is at or under the gate (version 5;
    /// of an older chart, made from its loudness curve by the same weighting).
    silent_spans: Vec<[f64; 2]>,
    /// The stretches where the low hits run at 2 to 4 times the beat grid (version 6 of the feed
    /// layout; a chart of an older one has none). A side signal: the beat grid is not changed by
    /// it, and only [`ChartState::roll`] reads it.
    kick_rolls: Vec<KickRoll>,
    /// The quarter notes before each beat, from the first (see [`Chart::finish`]); not in the
    /// feed layout, made again by whoever makes or decodes the chart.
    #[serde(skip)]
    quarter_pos: Vec<f64>,
    /// How many beats the scenes' pace counts as one over the whole song: the divisor most of its
    /// heard time is shown at (see [`Chart::pace_over`]); made by [`Chart::finish`], not in the
    /// feed layout.
    #[serde(skip)]
    visual_pace_divisor: u32,
    /// Whether some beat of the song is shown slow (see [`feels_slow`]), so that the scenes count
    /// all its beats in the visual count (see [`seg_divisor`]) and never switch between two
    /// counts; made by [`Chart::finish`].
    #[serde(skip)]
    visual_pace_slow: bool,
    /// For each beat, the visual beats before it, counted from the song's first downbeat so that
    /// every beat at bar position 0 is a whole number whatever the pickup or the meter changes;
    /// empty where the song is not shown slow. Made by [`Chart::finish`].
    #[serde(skip)]
    visual_beat_pos: Vec<f64>,
    /// The same in the quarter notes `ChartState::visual_beat` counts (a visual beat is
    /// `quarters / divisor` quarters of the beat's meter).
    #[serde(skip)]
    visual_quarter_pos: Vec<f64>,
    /// For each section, the loudness-weighted median `feel` (Hz) of its interior heard frames; 0
    /// where it has none (see [`Chart::section_feel_of`] and [`Chart::finish`]). What a section's
    /// pace is read from, and what the motion speed sways around (`ChartState::section_feel`).
    #[serde(skip)]
    section_feel: Vec<f64>,
    /// Non-empty sections with positive `feel` filled from the nearest positive neighbour, for
    /// [`Chart::section_feel_smooth_at`]. Made by [`Chart::finish`].
    #[serde(skip)]
    smooth_sections: Vec<SmoothSection>,
    /// Zero-phase box-smoothed audibility curve (half-width `feel_win / 4`). Made by
    /// [`Chart::finish`].
    #[serde(skip)]
    audible_smooth: Vec<f64>,
    /// Cached `chart_analyzer::Params::default().feel_win` so [`Chart::section_feel_smooth_at`]
    /// never allocates per frame. Made by [`Chart::finish`].
    #[serde(skip)]
    feel_win: f64,
    /// For each beat, whether its bar is shown slow (see [`feels_slow`]); empty where no beat is.
    /// Made by [`Chart::finish`].
    #[serde(skip)]
    beat_slow: Vec<bool>,
}

/// What [`Chart`] reads from the version 6 layout: its fields but for those made from the rest.
/// A chart is only ever made from it through [`Chart::check_meter`], [`Chart::check_anticipation`],
/// [`Chart::check_loudness`], [`Chart::check_kick_rolls`] and [`Chart::finish`], so whatever deserializes one (the feed's decode or serde on its own)
/// gets a chart the lookups can use.
#[derive(Deserialize)]
struct ChartWire {
    beats: Vec<Beat>,
    beats_per_bar: f64,
    meter_confidence: f64,
    sections: Vec<Section>,
    song: Arc<[SongSection]>,
    streams: [Vec<(f64, f64)>; 5],
    lead: Vec<Lead>,
    curves: CurvesWire,
    song_feel: f64,
    tempo_confidence: f64,
    motion_octave: i32,
    drum_weight: f64,
    lra: f64,
    meter_segments: Vec<MeterSeg>,
    anticipation: Vec<f64>,
    section_loudness_lu: Vec<f64>,
    loudness_p10: f64,
    silent_spans: Vec<[f64; 2]>,
    kick_rolls: Vec<KickRoll>,
}

impl TryFrom<ChartWire> for Chart {
    type Error = String;

    fn try_from(w: ChartWire) -> Result<Self, String> {
        let chart = Self {
            beats: w.beats,
            beats_per_bar: w.beats_per_bar,
            meter_confidence: w.meter_confidence,
            sections: w.sections,
            song: w.song,
            streams: w.streams,
            lead: w.lead,
            curves: w.curves,
            song_feel: w.song_feel,
            tempo_confidence: w.tempo_confidence,
            motion_octave: w.motion_octave,
            drum_weight: w.drum_weight,
            lra: w.lra,
            meter_segments: w.meter_segments,
            anticipation: w.anticipation,
            section_loudness_lu: w.section_loudness_lu,
            loudness_p10: w.loudness_p10,
            silent_spans: w.silent_spans,
            kick_rolls: w.kick_rolls,
            quarter_pos: vec![],
            visual_pace_divisor: 0,
            visual_pace_slow: false,
            visual_beat_pos: vec![],
            visual_quarter_pos: vec![],
            section_feel: vec![],
            smooth_sections: vec![],
            audible_smooth: vec![],
            feel_win: 0.0,
            beat_slow: vec![],
        };
        chart.check_meter()?;
        chart.check_anticipation()?;
        chart.check_loudness()?;
        chart.check_kick_rolls()?;
        Ok(chart.finish())
    }
}

/// Version 5 of the feed layout (the loudness fields, no kick rolls), frozen: what [`ChartWire`]
/// was before the kick rolls. A chart written then still decodes through it (see the byte-pinned
/// `V5_CHART` of the tests), and reads with no kick rolls.
#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct ChartV5 {
    beats: Vec<Beat>,
    beats_per_bar: f64,
    meter_confidence: f64,
    sections: Vec<Section>,
    song: Arc<[SongSection]>,
    streams: [Vec<(f64, f64)>; 5],
    lead: Vec<Lead>,
    curves: CurvesWire,
    song_feel: f64,
    tempo_confidence: f64,
    motion_octave: i32,
    drum_weight: f64,
    lra: f64,
    meter_segments: Vec<MeterSeg>,
    anticipation: Vec<f64>,
    section_loudness_lu: Vec<f64>,
    loudness_p10: f64,
    silent_spans: Vec<[f64; 2]>,
}

impl TryFrom<ChartV5> for Chart {
    type Error = String;

    fn try_from(v5: ChartV5) -> Result<Self, String> {
        let chart = Self {
            beats: v5.beats,
            beats_per_bar: v5.beats_per_bar,
            meter_confidence: v5.meter_confidence,
            sections: v5.sections,
            song: v5.song,
            streams: v5.streams,
            lead: v5.lead,
            curves: v5.curves,
            song_feel: v5.song_feel,
            tempo_confidence: v5.tempo_confidence,
            motion_octave: v5.motion_octave,
            drum_weight: v5.drum_weight,
            lra: v5.lra,
            meter_segments: v5.meter_segments,
            anticipation: v5.anticipation,
            section_loudness_lu: v5.section_loudness_lu,
            loudness_p10: v5.loudness_p10,
            silent_spans: v5.silent_spans,
            kick_rolls: vec![],
            quarter_pos: vec![],
            visual_pace_divisor: 0,
            visual_pace_slow: false,
            visual_beat_pos: vec![],
            visual_quarter_pos: vec![],
            section_feel: vec![],
            smooth_sections: vec![],
            audible_smooth: vec![],
            feel_win: 0.0,
            beat_slow: vec![],
        };
        chart.check_meter()?;
        chart.check_anticipation()?;
        chart.check_loudness()?;
        Ok(chart.finish())
    }
}

/// Version 4 of the feed layout (the anticipation, no section loudness, no loudness percentile and
/// no silent spans), frozen: what [`ChartV5`] was before them. A chart written then still
/// decodes through it (see the byte-pinned `V4_CHART` of the tests), and reads with the three made
/// from its own loudness curve and its sections' energies on the frozen scale.
#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct ChartV4 {
    beats: Vec<Beat>,
    beats_per_bar: f64,
    meter_confidence: f64,
    sections: Vec<Section>,
    song: Arc<[SongSection]>,
    streams: [Vec<(f64, f64)>; 5],
    lead: Vec<Lead>,
    curves: CurvesWire,
    song_feel: f64,
    tempo_confidence: f64,
    motion_octave: i32,
    drum_weight: f64,
    lra: f64,
    meter_segments: Vec<MeterSeg>,
    anticipation: Vec<f64>,
}

impl TryFrom<ChartV4> for Chart {
    type Error = String;

    fn try_from(v4: ChartV4) -> Result<Self, String> {
        let chart = Self {
            beats: v4.beats,
            beats_per_bar: v4.beats_per_bar,
            meter_confidence: v4.meter_confidence,
            sections: v4.sections,
            song: v4.song,
            streams: v4.streams,
            lead: v4.lead,
            curves: v4.curves,
            song_feel: v4.song_feel,
            tempo_confidence: v4.tempo_confidence,
            motion_octave: v4.motion_octave,
            drum_weight: v4.drum_weight,
            lra: v4.lra,
            meter_segments: v4.meter_segments,
            anticipation: v4.anticipation,
            section_loudness_lu: vec![],
            loudness_p10: 0.0,
            silent_spans: vec![],
            kick_rolls: vec![],
            quarter_pos: vec![],
            visual_pace_divisor: 0,
            visual_pace_slow: false,
            visual_beat_pos: vec![],
            visual_quarter_pos: vec![],
            section_feel: vec![],
            smooth_sections: vec![],
            audible_smooth: vec![],
            feel_win: 0.0,
            beat_slow: vec![],
        };
        chart.check_meter()?;
        chart.check_anticipation()?;
        Ok(chart.with_frozen_loudness().finish())
    }
}

/// Version 3 of the feed layout (the prefix, meter segments, no anticipation), frozen: what
/// [`ChartV4`] was before the anticipation. A chart written then still decodes through it (see
/// the byte-pinned `V3_CHART` of the tests), and reads with an anticipation made from its
/// sections.
#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct ChartV3 {
    beats: Vec<Beat>,
    beats_per_bar: f64,
    meter_confidence: f64,
    sections: Vec<Section>,
    song: Arc<[SongSection]>,
    streams: [Vec<(f64, f64)>; 5],
    lead: Vec<Lead>,
    curves: CurvesWire,
    song_feel: f64,
    tempo_confidence: f64,
    motion_octave: i32,
    drum_weight: f64,
    lra: f64,
    meter_segments: Vec<MeterSeg>,
}

impl TryFrom<ChartV3> for Chart {
    type Error = String;

    fn try_from(v3: ChartV3) -> Result<Self, String> {
        let chart = Self {
            beats: v3.beats,
            beats_per_bar: v3.beats_per_bar,
            meter_confidence: v3.meter_confidence,
            sections: v3.sections,
            song: v3.song,
            streams: v3.streams,
            lead: v3.lead,
            curves: v3.curves,
            song_feel: v3.song_feel,
            tempo_confidence: v3.tempo_confidence,
            motion_octave: v3.motion_octave,
            drum_weight: v3.drum_weight,
            lra: v3.lra,
            meter_segments: v3.meter_segments,
            anticipation: vec![],
            section_loudness_lu: vec![],
            loudness_p10: 0.0,
            silent_spans: vec![],
            kick_rolls: vec![],
            quarter_pos: vec![],
            visual_pace_divisor: 0,
            visual_pace_slow: false,
            visual_beat_pos: vec![],
            visual_quarter_pos: vec![],
            section_feel: vec![],
            smooth_sections: vec![],
            audible_smooth: vec![],
            feel_win: 0.0,
            beat_slow: vec![],
        };
        chart.check_meter()?;
        Ok(chart.with_frozen_loudness().finish())
    }
}

/// The curves of the feed layout from version 2 on, frozen: `chart_analyzer::chart::Curves` as it
/// is today (10 fields, same order and types). The analyzer's own type may grow, and a field added
/// there would change what bincode reads and writes; this copy keeps the layout of the versions
/// that use it (2, 3 and later) where it was.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct CurvesWire {
    hop: f64,
    loudness: Vec<f64>,
    brightness: Vec<f64>,
    percussive: Vec<f64>,
    beat_conf: Vec<f64>,
    feel: Vec<f64>,
    harmonic_change: Vec<f64>,
    note_density: Vec<f64>,
    swell: Vec<f64>,
    drum_weight: Vec<f64>,
}

impl From<Curves> for CurvesWire {
    fn from(c: Curves) -> Self {
        Self {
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
        }
    }
}

/// A stretch of the song in one meter, as `chart_analyzer::bundle::MeterSegment` has it but for
/// the note values the scenes do not read. Segments are half open, `[start, end)` (the last
/// closed), and each beat belongs to the segment its time is in.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct MeterSeg {
    start: f64,
    end: f64,
    /// How many beats a bar of the segment has, 2 to 7.
    beats_per_bar: u32,
    /// How long one beat of the segment is in quarter notes, as a ratio: 1/1 for a quarter-note
    /// beat, 1/2 for the eighth-note beat of 5/8 and 7/8, 3/2 for the dotted-quarter beat of 6/8,
    /// 9/8 and 12/8.
    beat_quarter_num: u16,
    beat_quarter_den: u16,
    confidence: f64,
}

impl MeterSeg {
    /// The length of one beat in quarter notes.
    fn quarters(&self) -> f64 {
        f64::from(self.beat_quarter_num) / f64::from(self.beat_quarter_den)
    }
}

/// Version 2 of the feed layout (the prefix, no meter segments), frozen: [`Chart`] before the
/// meter segments. A chart written then still decodes through it (see the byte-pinned `V2_CHART`
/// of the tests).
#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct ChartV2 {
    beats: Vec<Beat>,
    beats_per_bar: f64,
    meter_confidence: f64,
    sections: Vec<Section>,
    /// The sections as the director learns them ahead (`ChartState::song`), made once.
    song: Arc<[SongSection]>,
    /// `(time, strength)` per stream, in the order of [`STREAMS`].
    streams: [Vec<(f64, f64)>; 5],
    lead: Vec<Lead>,
    curves: CurvesWire,
    song_feel: f64,
    /// How sure the analysis is of the tempo, 0 to 1.
    tempo_confidence: f64,
    /// The scene's motion speed is `bpm * 2^motion_octave` (see `Tempo::motion_octave` of the
    /// analyzer); 0 where the grid and the motion are the same.
    motion_octave: i32,
    /// How much the song sounds like it has drums, 0 to 1; 1 where it was not measured.
    drum_weight: f64,
    /// The song's loudness range in LU (see `chart_analyzer::chart::Chart::lra`); 0 where it was
    /// not measured.
    lra: f64,
}

/// The magic that opens a feed chart of version 2 and later. 0xFF is never the first byte of a
/// version 1 chart (the varint of its first length stops at 254 as a tag), so the two cannot be
/// mistaken, and an old decoder fails on a new chart at once.
const MAGIC: [u8; 4] = *b"\xFFRCH";
/// The prefix of a feed that carries a meter tree after the version 1 chart, as an earlier hub
/// wrote it. The first byte is 255, which a bincode varint beat count never starts with (see
/// [`MAGIC`], which also starts with it: the second byte, 1, tells the two apart). The tree is read
/// and dropped: the meter of a bar now comes from the chart's own meter segments.
const METER_FEED: [u8; 2] = [0xff, 1];
/// The version of the feed layout [`Chart::encode`] writes, the byte after [`MAGIC`].
const VERSION: u8 = 6;
/// A song whose drum weight is under this has no drums (see [`Chart::drumless`]).
pub const DRUMLESS_BELOW: f64 = 0.5;
/// The motion octave a decoded chart may hold; the analyzer writes -1, 0 or 1.
const MOTION_OCTAVE_MAX: i32 = 3;
/// How long [`ChartState::roll`] takes to rise from 0 to 1 at the start of a kick roll, and to
/// fall at its end (seconds). A 0.5 s smoothstep is not a flash under WCAG 2.2 SC 2.3.1 (three
/// flashes in any second).
const ROLL_RAMP: f64 = 0.5;
/// A song at or above this tempo (quarter notes a minute) that also feels slow (see
/// [`VISUAL_HALF_FEEL`]) has its beat shown at half speed (see [`Chart::visual_pace_divisor`]).
pub const VISUAL_HALF_BPM: f64 = 140.0;
/// A song under this `feel` (Hz) at [`VISUAL_HALF_BPM`] or above is slow to the ear whatever the
/// grid says: a symphony at 178 bpm feels 2.9 Hz, a rock song at the same tempo 4 Hz or more.
pub const VISUAL_HALF_FEEL: f64 = 3.5;
/// A stretch with no drums to carry its grid (drum weight 0) is a candidate for half its beat from
/// this tempo (quarter notes a minute) instead of [`VISUAL_HALF_BPM`]: about 2 Hz, the tempo
/// listeners tap most readily, over which a grid with no kick is heard as a subdivision.
pub const VISUAL_HALF_BPM_DRUMLESS: f64 = 120.0;
/// How many `feel_win` windows of one-octave evidence a stretch needs to depart from the song's
/// visual pace (3 × 8 s = 24 s, matching `director.cadence.slow`).
const VISUAL_PACE_SWITCH_WINDOWS: f64 = 3.0;

/// The tempo gate (quarter notes a minute) at which a stretch with drum weight `drums` becomes a
/// candidate for half its beat: continuous from [`VISUAL_HALF_BPM_DRUMLESS`] at 0 to
/// [`VISUAL_HALF_BPM`] at 1.
fn visual_half_bpm(drums: f64) -> f64 {
    let d = drums.clamp(0.0, 1.0);
    VISUAL_HALF_BPM_DRUMLESS + (VISUAL_HALF_BPM - VISUAL_HALF_BPM_DRUMLESS) * d
}

/// Whether a stretch at `bpm` quarter notes a minute that feels `feel` Hz, with a drum weight of
/// `drums`, is heard at a slower beat than its grid: its tempo is at least [`visual_half_bpm`]
/// ([`VISUAL_HALF_BPM_DRUMLESS`] at 0 drums, [`VISUAL_HALF_BPM`] at full drums) and its `feel` is
/// above 0 and under [`VISUAL_HALF_FEEL`]. A value that is not a number makes it false.
pub fn feels_slow(bpm: f64, feel: f64, drums: f64) -> bool {
    !drums.is_nan()
        && bpm.is_finite()
        && bpm >= visual_half_bpm(drums)
        && feel > 0.0
        && feel < VISUAL_HALF_FEEL
}

/// How many beats of a meter of `beats_per_bar` the scenes count as one in a song shown slow
/// (`slow`), so that a count of them never crosses a bar: 2 for an even meter (4/4, 2/4, 6/8), 3
/// for three beats to the bar (3/4, 9/8: one beat a bar, as a conductor in one), and 1 for the
/// other odd meters, which are not split, and for a song that is not shown slow.
pub fn seg_divisor(beats_per_bar: u32, slow: bool) -> u32 {
    match (slow, beats_per_bar) {
        (false, _) => 1,
        (true, 3) => 3,
        (true, n) if n % 2 == 0 => 2,
        _ => 1,
    }
}

/// Version 1 of the feed layout (no prefix), frozen: [`Chart`] before the tempo confidence, the
/// motion octave and the drum weight. A chart written then still decodes through it. `Section`,
/// `Lead` and `SongSection` are the crate's own, and a change to any of them, or to the
/// analyzer's `Beat` or `Curves`, changes the layout: it needs a version bump, and a frozen copy
/// of the old type here (see the byte-pinned `V2_CHART` of the tests).
#[derive(Deserialize)]
struct ChartV1 {
    beats: Vec<BeatV1>,
    beats_per_bar: f64,
    meter_confidence: f64,
    sections: Vec<Section>,
    song: Arc<[SongSection]>,
    streams: [Vec<(f64, f64)>; 5],
    lead: Vec<Lead>,
    curves: CurvesV1,
    song_feel: f64,
}

/// A beat of [`ChartV1`], as `chart_analyzer::chart::Beat` was then.
#[derive(Deserialize)]
struct BeatV1 {
    t: f64,
    bar: i64,
    pos: i64,
    strength: f64,
    confidence: f64,
}

/// The curves of [`ChartV1`], as `chart_analyzer::chart::Curves` was then.
#[derive(Deserialize)]
struct CurvesV1 {
    hop: f64,
    loudness: Vec<f64>,
    brightness: Vec<f64>,
    percussive: Vec<f64>,
    beat_conf: Vec<f64>,
    feel: Vec<f64>,
}

impl From<ChartV1> for Chart {
    fn from(v1: ChartV1) -> Self {
        Chart::unfinished_v1(v1).finish()
    }
}

impl Chart {
    /// A version 1 chart reads as one with no tempo confidence, no motion octave and the full
    /// drum weight, which is what the song was drawn with then. Not [`Chart::finish`]ed, so that
    /// a decoder can check the numbers first.
    fn unfinished_v1(v1: ChartV1) -> Self {
        Self {
            beats: v1
                .beats
                .into_iter()
                .map(|b| Beat {
                    t: b.t,
                    bar: b.bar,
                    pos: b.pos,
                    strength: b.strength,
                    confidence: b.confidence,
                })
                .collect(),
            beats_per_bar: v1.beats_per_bar,
            meter_confidence: v1.meter_confidence,
            sections: v1.sections,
            song: v1.song,
            streams: v1.streams,
            lead: v1.lead,
            curves: CurvesWire {
                hop: v1.curves.hop,
                loudness: v1.curves.loudness,
                brightness: v1.curves.brightness,
                percussive: v1.curves.percussive,
                beat_conf: v1.curves.beat_conf,
                feel: v1.curves.feel,
                harmonic_change: vec![],
                note_density: vec![],
                swell: vec![],
                drum_weight: vec![],
            },
            song_feel: v1.song_feel,
            tempo_confidence: 0.0,
            motion_octave: 0,
            drum_weight: 1.0,
            lra: 0.0,
            meter_segments: vec![],
            anticipation: vec![],
            section_loudness_lu: vec![],
            loudness_p10: 0.0,
            silent_spans: vec![],
            kick_rolls: vec![],
            quarter_pos: vec![],
            visual_pace_divisor: 0,
            visual_pace_slow: false,
            visual_beat_pos: vec![],
            visual_quarter_pos: vec![],
            section_feel: vec![],
            smooth_sections: vec![],
            audible_smooth: vec![],
            feel_win: 0.0,
            beat_slow: vec![],
        }
        .with_frozen_loudness()
    }
}

impl From<ChartV2> for Chart {
    fn from(v2: ChartV2) -> Self {
        Chart::unfinished_v2(v2).finish()
    }
}

impl Chart {
    /// A version 2 chart reads as one meter all through, of quarter-note beats and as many beats
    /// to the bar as it said: what the song was drawn with then. Not [`Chart::finish`]ed, as
    /// [`Chart::unfinished_v1`].
    fn unfinished_v2(v2: ChartV2) -> Self {
        Self {
            beats: v2.beats,
            beats_per_bar: v2.beats_per_bar,
            meter_confidence: v2.meter_confidence,
            sections: v2.sections,
            song: v2.song,
            streams: v2.streams,
            lead: v2.lead,
            curves: v2.curves,
            song_feel: v2.song_feel,
            tempo_confidence: v2.tempo_confidence,
            motion_octave: v2.motion_octave,
            drum_weight: v2.drum_weight,
            lra: v2.lra,
            meter_segments: vec![],
            anticipation: vec![],
            section_loudness_lu: vec![],
            loudness_p10: 0.0,
            silent_spans: vec![],
            kick_rolls: vec![],
            quarter_pos: vec![],
            visual_pace_divisor: 0,
            visual_pace_slow: false,
            visual_beat_pos: vec![],
            visual_quarter_pos: vec![],
            section_feel: vec![],
            smooth_sections: vec![],
            audible_smooth: vec![],
            feel_win: 0.0,
            beat_slow: vec![],
        }
        .with_frozen_loudness()
    }
}

/// Musical event category returned by [`Chart::events_in`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartEventKind {
    Beat,
    Low,
    Mid,
    High,
    Accent,
}

/// A single timestamped musical event from an offline [`Chart`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartEvent {
    /// Song time in seconds.
    pub time: f32,
    /// Normalized event strength (`0..=1`).
    pub strength: f32,
    /// Event category.
    pub kind: ChartEventKind,
}

impl ChartEvent {
    /// Whether this is a beat whose strength is gone (under 0.02): a scene makes no beat response
    /// of it. `Chart::events_in` hands a beat's strength as the chart has it (0 to 1), so a beat
    /// that the semantic prior's beatless hint took the strength off is silent; so is a beat the
    /// analysis itself gave under 0.02.
    pub fn beat_is_silent(&self) -> bool {
        self.kind == ChartEventKind::Beat && self.strength < 0.02
    }
}

/// The latest onset of a stream at one moment: how many there have been and the last one.
///
/// Comparing the counts of two frames tells exactly how many onsets lay between them, which the
/// fading envelope in [`ChartState::events`] cannot (two quick onsets blur into one).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LatestOnset {
    /// Onsets at or before now; 0 means none yet (then `time` and `strength` are 0 too).
    pub count: usize,
    /// Song time (seconds) and strength (0 to about 1) of the latest one.
    pub time: f64,
    pub strength: f64,
}

/// The chart at one moment, for the scenes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChartState {
    /// Tempo in quarter notes a minute over the beats around now; 0 without beats.
    pub bpm: f64,
    /// Quarter notes since the first beat, with the phase as the fraction (a beat of 7/8 is half
    /// a quarter note, one of 9/8 three halves). Grows linearly between beats and is
    /// extrapolated before the first and after the last.
    pub beat: f64,
    pub beat_confidence: f64,
    /// Bars since the first, with the phase within the bar as the fraction.
    pub bar: f64,
    /// How many beats the bar has at this beat (the meter segment's).
    pub beats_per_bar: f64,
    /// How long the bar is in quarter notes, the unit of [`ChartState::beat`]: the beats to the
    /// bar times the length of a beat (4 in 4/4, 3.5 in 7/8, 4.5 in 9/8). 0 in a state that was
    /// not made by [`Chart::at`].
    pub bar_quarters: f64,
    /// Beats of the meter's own grid since the first one, with the phase as the fraction: the
    /// count that goes up at each beat the ear takes (every eighth of 7/8, every dotted quarter
    /// of 9/8). Where every beat is a quarter note it is [`ChartState::beat`].
    pub grid_beat: f64,
    pub meter_confidence: f64,
    /// Index of the section, its label (0 for "A") and how many earlier sections had the label.
    pub section: f64,
    pub section_label: f64,
    pub section_repeat: f64,
    pub section_energy: f64,
    /// Where this section's energy ranks in the song, 0 to 1 (the share of the song's time in
    /// quieter sections): how high it is against the rest of the song.
    pub section_rank: f64,
    /// Label and energy of the next section (those of this one in the last section).
    pub next_label: f64,
    pub next_energy: f64,
    /// The biggest rise of energy from one section to the next among the boundaries after the next
    /// section start (0 where there is none): a section start that lifts by less than this is not
    /// the song's last lift (see `Director::set_song_ahead`).
    pub later_rise: f64,
    /// Seconds since the section started and until it ends.
    pub section_time: f64,
    pub section_left: f64,
    pub section_confidence: f64,
    /// Every section of the song with its level, shared by all frames of the chart (cloning it is
    /// a counter), for the director to tell which later section suits a shot (see
    /// `Director::set_song`). None where the chart has no sections.
    pub song: Option<Arc<[SongSection]>>,
    /// Onset envelopes of the streams (low, mid, high, harmonic, phrase): the latest onset's
    /// strength, fading.
    pub events: [f64; 5],
    /// The latest onset of each stream, in the order of [`ChartState::events`].
    pub latest: [LatestOnset; 5],
    /// The leading stream (0 none, 1 low, 2 mid, 3 high, 4 harmonic) and its envelope.
    pub lead: f64,
    pub lead_event: f64,
    pub loudness: f64,
    /// How much is heard now, 0 to 1: the loudness against the loudness from which the song counts
    /// as fully heard (see [`audible_of`]).
    pub audible: f64,
    pub brightness: f64,
    pub percussive: f64,
    /// How clear the pulse is around now.
    pub pulse: f64,
    /// How fast it sounds now and over the whole song: the centroid of the modulation spectrum
    /// of the spectrum's change, about 3 Hz for a ballad to 7 for drum and bass; 0 if the chart
    /// predates it.
    pub feel: f64,
    pub song_feel: f64,
    /// How many beats the scenes count as one (see [`Chart::visual_pace_divisor`]); 0 in a state
    /// that was not made by [`Chart::at`], which counts as 1.
    pub visual_pace_divisor: u32,
    /// The song feels slow at a fast grid (see [`Chart::visual_pace_divisor`]): every beat of it,
    /// of a meter with divisor 1 too, is counted in `visual_grid_beat` and `visual_beat`.
    pub visual_pace_slow: bool,
    /// The `feel` (Hz) of the section around now, the loudness-weighted median of its interior
    /// heard frames (see [`Chart::section_feel_of`]); 0 where it is not known (no sections, no feel
    /// curve, or a section with no heard frame).
    pub section_feel: f64,
    /// [`ChartState::section_feel`] smoothed with a `C^1` cubic smoothstep across contiguous
    /// section boundaries and gaps (see [`Chart::section_feel_smooth_at`]); 0 where not known.
    /// What `tempo` sways around (see `scene::signals`).
    pub section_feel_smooth: f64,
    /// Zero-phase box-smoothed audibility around now (half-width `feel_win / 4`), 0 to 1; `None`
    /// when the chart has no valid loudness curve (or in a state not made by [`Chart::at`]).
    pub audible_smooth: Option<f64>,
    /// How much of the section around now is heard, 0 to 1 (`audible_of(section_energy,
    /// loudness_p10)`); `None` when the chart has no sections (or in a state not made by
    /// [`Chart::at`]).
    pub section_audible: Option<f64>,
    /// The grid beat as the scenes count it where [`ChartState::visual_pace_slow`] is set: a
    /// whole number at each beat at position 0 of its bar, `1 / divisor` more at each beat. Else
    /// it is `grid_beat`.
    pub visual_grid_beat: f64,
    /// `beat` in the quarter notes of the same visual count (`bar_quarters / divisor` to the
    /// bar). Else it is `beat`.
    pub visual_beat: f64,
    /// The sound is under the song's gate, as the S time weighting (one second) hears it: a song's
    /// silent end or a gap of a second or more. The chart's beats go on through it at the last
    /// tempo, but there is no beat there to follow, so scenes are told of none (see
    /// [`crate::scene::inputs::music`]).
    pub silent: bool,
    /// The scene's motion speed is the beat's `bpm * 2^motion_octave`: 0 where they agree.
    pub motion_octave: i32,
    /// How sure the analysis is of the tempo, 0 to 1 (0 in a chart that predates it).
    pub tempo_confidence: f64,
    /// How much the song sounds like it has drums, 0 to 1. [`Chart::at`] fills it in; a
    /// default state, which is no chart, has 0.
    pub drum_weight: f64,
    /// The song's loudness range in LU (see `chart_analyzer::chart::Chart::lra`); 0 where it was
    /// not measured (a chart of version 1, or silence). [`Chart::at`] fills it in.
    pub lra: f64,
    /// How much the next section's start is being announced, 0 to 1 (0 in a song of fewer than
    /// two sections): the chart's anticipation curve at this time.
    pub anticipation: f64,
    /// The drum weight here, 0 to 1 (see [`Chart::drum_at`]). `None` in a state that
    /// [`Chart::at`] did not make, which counts the beats it trusts as hits, as before.
    pub drum_local: Option<f64>,
    /// How far inside a kick roll the song is, 0 to 1 (see [`Chart::roll_at`]): a smooth rise
    /// and fall around each roll, never a hit time. A side signal for the scenes' mood; it is not
    /// the beat clock and not a flash.
    pub roll: f64,
}

impl Chart {
    /// Encode a completed analysis for the renderer feed: the version 6 layout, which opens with
    /// [`MAGIC`] and [`VERSION`].
    pub fn encode(&self) -> anyhow::Result<Vec<u8>> {
        let mut bytes = MAGIC.to_vec();
        bytes.push(VERSION);
        bincode_serde::encode_into_std_write(self, &mut bytes, config::standard())?;
        Ok(bytes)
    }

    /// Decode a chart supplied by the renderer feed: version 6 (with the prefix), version 5 (with
    /// it, without the kick rolls), version 4 (with
    /// it, without the section loudness, the loudness percentile and the silent spans), version 3 (with
    /// it, without the anticipation), version 2 (without meter segments either) or version 1
    /// (without the prefix), which read with the defaults of what they lack. A prefix with another version is an error, and so is a chart whose meter
    /// segments cannot be used: the scenes divide by them.
    pub fn decode(bytes: &[u8]) -> anyhow::Result<Self> {
        anyhow::ensure!(
            bytes.len() <= MAX_CHART_BYTES,
            "chart has {} bytes, more than the {MAX_CHART_BYTES} allowed",
            bytes.len()
        );
        let (mut chart, legacy) = if let Some(payload) = bytes.strip_prefix(&METER_FEED) {
            // The version 1 chart with a meter tree after it; the tree is of no use here.
            let ((chart, _tree), consumed) = bincode_serde::decode_from_slice::<
                (ChartV1, chart_analyzer::meter_tree::MeterTimeline),
                _,
            >(payload, feed_config())?;
            anyhow::ensure!(consumed == payload.len(), "chart has trailing bytes");
            (Self::unfinished_v1(chart), true)
        } else if bytes.first() == Some(&MAGIC[0]) {
            let body = bytes
                .strip_prefix(&MAGIC)
                .ok_or_else(|| anyhow::anyhow!("chart has a bad magic"))?;
            let (&version, body) = body
                .split_first()
                .ok_or_else(|| anyhow::anyhow!("chart has no version"))?;
            match version {
                6 => (decode_whole::<Self>(body)?, false),
                5 => (
                    Self::try_from(decode_whole::<ChartV5>(body)?).map_err(anyhow::Error::msg)?,
                    false,
                ),
                4 => (
                    Self::try_from(decode_whole::<ChartV4>(body)?).map_err(anyhow::Error::msg)?,
                    false,
                ),
                3 => (
                    Self::try_from(decode_whole::<ChartV3>(body)?).map_err(anyhow::Error::msg)?,
                    false,
                ),
                2 => (Self::unfinished_v2(decode_whole::<ChartV2>(body)?), true),
                _ => anyhow::bail!("chart has unknown version {version}"),
            }
        } else {
            (Self::unfinished_v1(decode_whole::<ChartV1>(bytes)?), true)
        };
        // A chart of version 1 or 2 has one meter, the beats to the bar it says; it must be a
        // whole number of 2 to 7 (what the analyzer writes), and the one segment it reads as must
        // fit its beats and sections, as the segments of version 3 do (decoding it checked those).
        if legacy {
            anyhow::ensure!(
                chart.beats_per_bar.fract() == 0.0 && (2.0..=7.0).contains(&chart.beats_per_bar),
                "chart has {} beats to the bar",
                chart.beats_per_bar
            );
            // The numbers and the order of what the chart is made from are checked before it is
            // (the work of making it depends on them), the segments it is made with after.
            chart.check_numbers().map_err(anyhow::Error::msg)?;
            chart = chart.finish();
            chart.check_meter().map_err(anyhow::Error::msg)?;
        }
        anyhow::ensure!(
            chart.beats_per_bar.is_finite(),
            "chart has a beats per bar that is not a number"
        );
        // A lead names none (0) or one of the streams, which `Chart::at` indexes with. A
        // decoded chart may hold anything, so refuse what the lookup cannot use.
        anyhow::ensure!(
            chart.lead.iter().all(|lead| {
                lead.stream.is_finite()
                    && lead.stream.fract() == 0.0
                    && (0.0..=STREAMS.len() as f64).contains(&lead.stream)
            }),
            "chart has an invalid lead stream"
        );
        #[cfg(test)]
        crate::probe::seen(
            "MOTION_OCTAVE_MAX",
            !(-MOTION_OCTAVE_MAX..=MOTION_OCTAVE_MAX).contains(&chart.motion_octave),
        );
        anyhow::ensure!(
            (-MOTION_OCTAVE_MAX..=MOTION_OCTAVE_MAX).contains(&chart.motion_octave),
            "chart has an invalid motion octave"
        );
        anyhow::ensure!(
            chart.drum_weight.is_finite() && chart.tempo_confidence.is_finite(),
            "chart has a value that is not a number"
        );
        anyhow::ensure!(
            chart.lra.is_finite() && chart.lra >= 0.0,
            "chart has an invalid loudness range"
        );
        let c = &chart.curves;
        anyhow::ensure!(
            [
                &c.harmonic_change,
                &c.note_density,
                &c.swell,
                &c.drum_weight,
                &chart.anticipation
            ]
            .iter()
            .all(|curve| curve.iter().all(|v| v.is_finite())),
            "chart has a curve value that is not a number"
        );
        Ok(chart)
    }

    /// The chart of an analysis, as the scenes look it up.
    pub fn from_analysis(chart: chart_analyzer::Chart) -> Self {
        // A chart of version 2 and under, or a bundle made before it, has no loudness of its
        // sections, no percentile and no silent spans: they are made from what it has. A bundle
        // with no sections cannot be told by the length of its section loudness, so a chart that
        // has a curve and none of the three is one too (a measured song always has a percentile
        // or a silent span).
        let unmeasured = chart.section_loudness_lu.is_empty()
            && chart.loudness_p10 == 0.0
            && chart.silent_spans.is_empty()
            && !chart.curves.loudness.is_empty();
        let legacy = chart.version < 3
            || chart.section_loudness_lu.len() != chart.sections.len()
            || unmeasured;
        let streams = chart.streams;
        let streams = [
            streams.low,
            streams.mid,
            streams.high,
            streams.harmonic,
            streams.phrase,
        ]
        .map(|s| {
            s.events
                .into_iter()
                .map(|[t, strength]| (t, strength))
                .collect()
        });
        let sections = chart
            .sections
            .into_iter()
            .map(|s| Section {
                start: s.start,
                end: s.end,
                label: s
                    .label
                    .bytes()
                    .next()
                    .map_or(0.0, |b| f64::from(b.saturating_sub(b'A'))),
                energy: s.energy,
                repeat: f64::from(s.repeat),
                confidence: s.confidence,
                rank: 0.0,
            })
            .collect();
        let sections = ranked(sections);
        let song = sections
            .iter()
            .map(|s| SongSection {
                start: s.start as f32,
                end: s.end as f32,
                level: section_level(s.energy, s.rank) as f32,
            })
            .collect();
        let lead = chart
            .lead
            .into_iter()
            .map(|l| Lead {
                start: l.start,
                end: l.end,
                stream: l
                    .stream
                    .and_then(|name| STREAMS.iter().position(|s| *s == name))
                    .map_or(0.0, |i| (i + 1) as f64),
            })
            .collect();
        let out = Self {
            beats: chart.beats,
            beats_per_bar: f64::from(chart.meter.beats_per_bar.max(1)),
            meter_confidence: chart.meter.confidence,
            sections,
            song,
            streams,
            lead,
            curves: CurvesWire::from(chart.curves),
            song_feel: chart.tempo.feel,
            tempo_confidence: chart.tempo.confidence,
            motion_octave: chart.tempo.motion_octave,
            drum_weight: chart.drum_weight,
            lra: chart.lra,
            meter_segments: vec![],
            anticipation: vec![],
            section_loudness_lu: chart.section_loudness_lu,
            loudness_p10: chart.loudness_p10,
            silent_spans: chart.silent_spans,
            kick_rolls: chart.kick_rolls,
            quarter_pos: vec![],
            visual_pace_divisor: 0,
            visual_pace_slow: false,
            visual_beat_pos: vec![],
            visual_quarter_pos: vec![],
            section_feel: vec![],
            smooth_sections: vec![],
            audible_smooth: vec![],
            feel_win: 0.0,
            beat_slow: vec![],
        };
        // The silent spans are what the song's tempo (so its visual pace) is measured over.
        let mut out = if legacy {
            out.with_frozen_loudness()
        } else {
            out
        }
        .finish();
        // Rolls the lookups cannot use are left out, as a decoded chart with them is refused.
        if out.check_kick_rolls().is_err() {
            out.kick_rolls.clear();
        }
        out
    }

    /// The chart of an analysis bundle, with the meter segments of its beats: what a song in an
    /// odd or changing meter needs for a tempo, a beat clock and a bar that hold across it. A
    /// bundle whose segments cannot be used reads as one meter of quarter-note beats, as
    /// [`Chart::from_analysis`] does.
    ///
    /// The chart's anticipation is the bundle's own curve where the bundle is valid, has at least
    /// two sections, and the curve has a value for each frame of the loudness; else it is made from the sections, as
    /// [`Chart::from_analysis`] does.
    pub fn from_bundle(bundle: &chart_analyzer::AnalysisBundle) -> Self {
        let mut chart = Self::from_analysis(bundle.to_chart());
        let segments: Vec<MeterSeg> = bundle
            .motion
            .meter_segments
            .iter()
            .map(|s| MeterSeg {
                start: s.start,
                end: s.end,
                beats_per_bar: s.beats_per_bar,
                beat_quarter_num: s.beat_quarter_num,
                beat_quarter_den: s.beat_quarter_den,
                confidence: s.confidence,
            })
            .collect();
        let fallback = std::mem::replace(&mut chart.meter_segments, segments);
        let valid = bundle.validate().is_ok();
        if !valid || chart.check_meter().is_err() {
            chart.meter_segments = fallback;
        }
        let curve = &bundle.curves.anticipation;
        // A song with fewer than two sections has nothing to announce: the bundle's curve is not
        // taken (`check_anticipation` would refuse it), and the one made from the sections is.
        if valid && chart.sections.len() >= 2 && curve.len() == chart.curves.loudness.len() {
            chart.anticipation.clone_from(curve);
        }
        chart.finish()
    }

    /// The chart of an owned analysis bundle, moving its curves, streams, beats, sections, and
    /// anticipation instead of cloning them. Output is identical to [`Chart::from_bundle`].
    pub fn from_bundle_owned(mut bundle: chart_analyzer::AnalysisBundle) -> Self {
        let valid = bundle.validate().is_ok();
        let segments: Vec<MeterSeg> = bundle
            .motion
            .meter_segments
            .iter()
            .map(|s| MeterSeg {
                start: s.start,
                end: s.end,
                beats_per_bar: s.beats_per_bar,
                beat_quarter_num: s.beat_quarter_num,
                beat_quarter_den: s.beat_quarter_den,
                confidence: s.confidence,
            })
            .collect();
        let anticipation = std::mem::take(&mut bundle.curves.anticipation);
        let mut chart = Self::from_analysis(bundle.into_chart());
        let fallback = std::mem::replace(&mut chart.meter_segments, segments);
        if !valid || chart.check_meter().is_err() {
            chart.meter_segments = fallback;
        }
        if valid && chart.sections.len() >= 2 && anticipation.len() == chart.curves.loudness.len() {
            chart.anticipation = anticipation;
        }
        chart.finish()
    }

    /// The chart with what is made from the rest of it: one meter of quarter-note beats if it has
    /// no meter segments, the anticipation of its sections if it has none (and has a loudness
    /// curve to be as long as), and the quarter notes before each beat. Every way to a chart ends
    /// here.
    fn finish(mut self) -> Self {
        if self.anticipation.is_empty() && !self.curves.loudness.is_empty() {
            let spans: Vec<AnticipationSpan> = self
                .sections
                .iter()
                .map(|s| AnticipationSpan {
                    start: s.start,
                    energy: s.energy,
                    repeat: s.repeat as u32,
                    confidence: s.confidence,
                })
                .collect();
            self.anticipation = anticipation_spans(
                &spans,
                self.curves.loudness.len(),
                &chart_analyzer::Params::default(),
            );
        }
        if self.meter_segments.is_empty() {
            let end = self
                .beats
                .last()
                .map_or(0.0, |b| b.t)
                .max(self.length())
                .max(0.0);
            let end = if !end.is_finite() {
                0.0
            } else if end == 0.0 && !(self.beats.is_empty() && self.sections.is_empty()) {
                // A song with something in it has a length.
                1.0
            } else {
                end
            };
            self.meter_segments = vec![MeterSeg {
                start: 0.0,
                end,
                // The analyzer's meters are 2 to 7 beats to the bar.
                beats_per_bar: if self.beats_per_bar.is_finite() {
                    self.beats_per_bar.round().clamp(2.0, 7.0) as u32
                } else {
                    4
                },
                beat_quarter_num: 1,
                beat_quarter_den: 1,
                confidence: if self.meter_confidence.is_finite() {
                    self.meter_confidence.clamp(0.0, 1.0)
                } else {
                    0.0
                },
            }];
        }
        let mut quarters = 0.0;
        self.quarter_pos = Vec::with_capacity(self.beats.len());
        for beat in &self.beats {
            self.quarter_pos.push(quarters);
            quarters += self.meter_at(beat.t).quarters();
        }
        self.feel_win = chart_analyzer::Params::default().feel_win;
        self.section_feel = (0..self.sections.len())
            .map(|i| self.section_feel_of(i).unwrap_or(0.0))
            .collect();
        self.smooth_sections.clear();
        let valid: Vec<(f64, f64, f64)> = self
            .sections
            .iter()
            .zip(&self.section_feel)
            .filter(|(s, _)| s.end > s.start && s.start.is_finite() && s.end.is_finite())
            .map(|(s, &f)| {
                (
                    s.start,
                    s.end,
                    if f.is_finite() && f > 0.0 { f } else { 0.0 },
                )
            })
            .collect();
        let m = valid.len();
        let mut prev_pos: Vec<Option<usize>> = vec![None; m];
        let mut last = None;
        for (i, &(_, _, f)) in valid.iter().enumerate() {
            if f > 0.0 {
                last = Some(i);
            }
            prev_pos[i] = last;
        }
        let mut next_pos: Vec<Option<usize>> = vec![None; m];
        let mut next = None;
        for (i, &(_, _, f)) in valid.iter().enumerate().rev() {
            if f > 0.0 {
                next = Some(i);
            }
            next_pos[i] = next;
        }
        if last.is_some() {
            self.smooth_sections = valid
                .iter()
                .enumerate()
                .map(|(i, &(start, end, f))| {
                    let feel = if f > 0.0 {
                        f
                    } else {
                        match (prev_pos[i], next_pos[i]) {
                            (Some(p), Some(q)) => {
                                let mid = 0.5 * (start + end);
                                let d_prev = (mid - valid[p].1).max(0.0);
                                let d_next = (valid[q].0 - mid).max(0.0);
                                if d_next < d_prev {
                                    valid[q].2
                                } else {
                                    valid[p].2
                                }
                            }
                            (Some(p), None) => valid[p].2,
                            (None, Some(q)) => valid[q].2,
                            (None, None) => f,
                        }
                    };
                    SmoothSection {
                        start,
                        end,
                        ln_feel: feel.ln(),
                    }
                })
                .collect();
        }
        self.audible_smooth.clear();
        if !self.curves.loudness.is_empty() && self.curves.hop > 0.0 && self.curves.hop.is_finite()
        {
            let n = self.curves.loudness.len();
            let r = (((self.feel_win / 4.0) / self.curves.hop).round() as usize).min(n);
            let mut prefix = Vec::with_capacity(n + 1);
            prefix.push(0.0);
            let mut acc = 0.0;
            for &v in &self.curves.loudness {
                let a = audible_of(v, self.loudness_p10);
                let a = if a.is_finite() {
                    a.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                acc += a;
                prefix.push(acc);
            }
            self.audible_smooth = (0..n)
                .map(|k| {
                    let lo = k.saturating_sub(r);
                    let hi = k.saturating_add(r).min(n - 1);
                    ((prefix[hi + 1] - prefix[lo]) / (hi - lo + 1) as f64).clamp(0.0, 1.0)
                })
                .collect();
        }
        let intervals = self.beat_intervals();
        let song_bpm = profile::median_of(&intervals);
        let song_slow = song_bpm
            .is_some_and(|bpm| feels_slow(bpm, self.song_feel, self.drum_weight.clamp(0.0, 1.0)));
        let section_slow = self.section_gears(&intervals, song_slow);
        let want = self.bar_gears(&section_slow, song_slow);
        self.beat_slow.clear();
        self.visual_beat_pos.clear();
        self.visual_quarter_pos.clear();
        if !want.is_empty() {
            // Visual beats are counted so that each beat at position 0 of its bar is a whole
            // number: a pickup starts part-way in, and a bar a change of meter cut short is
            // rounded up to the next whole number, so the count never goes back. A bar changes
            // gear only at its downbeat, and only where the new gear's bar starts: a whole number
            // of its bars from the count's start, so `floor(clock) % meter == 0` stays the downbeat.
            let whole = |x: f64| (x - x.round()).abs() < 1e-6;
            let mut slow = want[0];
            let n = self.beats.len();
            let mut gears = Vec::with_capacity(n);
            let mut pos = Vec::with_capacity(n);
            let mut quarter = Vec::with_capacity(n);
            let (mut vb, mut vq) = (0.0f64, 0.0f64);
            for (i, beat) in self.beats.iter().enumerate() {
                let seg = self.meter_at(beat.t);
                let q = seg.quarters();
                if i == 0 {
                    let d = f64::from(seg_divisor(seg.beats_per_bar, slow));
                    vb = beat.pos.max(0) as f64 / d;
                    vq = vb * q;
                } else if beat.pos == 0 {
                    let rounded = if whole(vb) { vb.round() } else { vb.ceil() };
                    vq += (rounded - vb) * q;
                    vb = rounded;
                    if want[i] != slow {
                        let d_new = seg_divisor(seg.beats_per_bar, want[i]);
                        if d_new == seg_divisor(seg.beats_per_bar, slow) {
                            slow = want[i];
                        } else {
                            let m = f64::from(seg.beats_per_bar) * q / f64::from(d_new);
                            // The count may not be whole bars of the new gear for good (after a
                            // change of meter or a short bar): then going on in the old gear
                            // would never get there, and the gear changes now. Going slow
                            // (`d_new > d_old`) is always whole at the downbeat.
                            let d_old = seg_divisor(seg.beats_per_bar, slow);
                            let step = f64::from(seg.beats_per_bar) * q / f64::from(d_old);
                            if m.fract() != 0.0
                                || m <= 0.0
                                || whole(vq / m)
                                || d_new > d_old
                                || !whole(vq / step)
                            {
                                slow = want[i];
                            }
                        }
                    }
                }
                let d = f64::from(seg_divisor(seg.beats_per_bar, slow));
                gears.push(slow);
                pos.push(vb);
                quarter.push(vq);
                vb += 1.0 / d;
                vq += q / d;
            }
            if gears.iter().any(|&g| g) {
                self.beat_slow = gears;
                self.visual_beat_pos = pos;
                self.visual_quarter_pos = quarter;
            }
        }
        self.visual_pace_slow = self.beat_slow.iter().any(|&g| g);
        self.visual_pace_divisor = self.pace_over(f64::NEG_INFINITY, f64::INFINITY, true);
        self
    }

    /// Whether each section is shown slow (see [`feels_slow`]), in order, decided by a 2-state
    /// Viterbi decode anchored at `song_slow` before the first section and after the last. A
    /// departure from `song_slow` pays [`VISUAL_PACE_SWITCH_WINDOWS`] feel windows of one-octave
    /// evidence. Below [`visual_half_bpm`], a continuous log-tempo penalty keeps genuinely slow
    /// movements at full beat even in a `song_slow` track.
    fn section_gears(&self, intervals: &[profile::Interval], song_slow: bool) -> Vec<bool> {
        let n = self.sections.len();
        if n == 0 {
            return vec![];
        }
        if self
            .section_feel
            .iter()
            .all(|&f| !(f.is_finite() && f > 0.0))
        {
            return vec![song_slow; n];
        }
        let feel_win = self.feel_win();
        let ln2 = LN_2;
        let switch_cost = VISUAL_PACE_SWITCH_WINDOWS * ln2;
        let song_ev = if song_slow && self.song_feel.is_finite() && self.song_feel > 0.0 {
            VISUAL_HALF_FEEL.ln() - self.song_feel.ln()
        } else {
            f64::NEG_INFINITY
        };
        let emissions: Vec<f64> = (0..n)
            .map(|i| {
                let s = &self.sections[i];
                let dur = (s.end - s.start).max(0.0);
                if !dur.is_finite() {
                    return 0.0;
                }
                let w = dur / feel_win;
                let f = self.section_feel[i];
                if !(f.is_finite() && f > 0.0) {
                    return 0.0;
                }
                let Some(bpm) = self.section_bpm(i, intervals) else {
                    return 0.0;
                };
                if !(bpm.is_finite() && bpm > 0.0) {
                    return 0.0;
                }
                let last = i + 1 == n;
                let drums = f64::from(self.section_drums(s.start, s.end, last));
                if !drums.is_finite() {
                    return 0.0;
                }
                let gate = visual_half_bpm(drums);
                let aud = audible_of(s.energy, self.loudness_p10);
                let mut raw = VISUAL_HALF_FEEL.ln() - f.ln();
                if song_slow {
                    raw = raw.max(song_ev);
                }
                let ev = raw.clamp(-ln2, ln2);
                if bpm < gate {
                    let tempo_ev = bpm.ln() - gate.ln();
                    w * (aud * ev).min(tempo_ev)
                } else {
                    w * aud * ev
                }
            })
            .collect();
        let home = usize::from(song_slow);
        let emit = |i: usize, st: usize| if st == 1 { emissions[i] } else { -emissions[i] };
        let mut dp = vec![[0.0f64; 2]; n];
        let mut prev = vec![[0usize; 2]; n];
        dp[0][0] = emit(0, 0) - if home == 0 { 0.0 } else { switch_cost };
        dp[0][1] = emit(0, 1) - if home == 1 { 0.0 } else { switch_cost };
        for i in 1..n {
            for st in 0..2 {
                let e = emit(i, st);
                let c_stay = dp[i - 1][st];
                let c_flip = dp[i - 1][1 - st] - switch_cost;
                if c_stay > c_flip + 1e-12 {
                    dp[i][st] = c_stay + e;
                    prev[i][st] = st;
                } else {
                    dp[i][st] = c_flip + e;
                    prev[i][st] = 1 - st;
                }
            }
        }
        let end_home = dp[n - 1][home];
        let end_other = dp[n - 1][1 - home] - switch_cost;
        let trailing_unmeasured_tie = emissions[n - 1] == 0.0
            && n >= 2
            && prev[n - 1][home] == 1 - home
            && (end_home - end_other).abs() <= 1e-12;
        let mut path = vec![0usize; n];
        path[n - 1] = if end_other > end_home + 1e-12 || trailing_unmeasured_tie {
            1 - home
        } else {
            home
        };
        for i in (1..n).rev() {
            path[i - 1] = prev[i][path[i]];
        }
        path.into_iter().map(|st| st == 1).collect()
    }

    /// Cached `chart_analyzer::Params::default().feel_win`, falling back if `finish` has not run.
    pub(super) fn feel_win(&self) -> f64 {
        if self.feel_win.is_finite() && self.feel_win > 0.0 {
            self.feel_win
        } else {
            chart_analyzer::Params::default().feel_win
        }
    }

    /// The `section_feel` (Hz) at `t`, smoothed with a `C^1` cubic smoothstep across contiguous
    /// section boundaries (half-width at most `feel_win / 4`) and across gaps between sections.
    fn section_feel_smooth_at(&self, t: f64) -> f64 {
        if self.smooth_sections.is_empty() || !t.is_finite() {
            return 0.0;
        }
        let smoothstep = |u: f64| {
            let u = u.clamp(0.0, 1.0);
            u * u * (3.0 - 2.0 * u)
        };
        let feel_win = self.feel_win();
        let max_hw = feel_win / 4.0;
        let contiguous = |a: &SmoothSection, b: &SmoothSection| (b.start - a.end).abs() <= 1e-9;
        let hw = |a: &SmoothSection, b: &SmoothSection| {
            max_hw.min(0.5 * (a.end - a.start).min(b.end - b.start))
        };
        let len = self.smooth_sections.len();
        let j = self
            .smooth_sections
            .partition_point(|s| s.start <= t)
            .saturating_sub(1);
        let cur = &self.smooth_sections[j];
        let ln_val = if t > cur.end && j + 1 < len {
            let next = &self.smooth_sections[j + 1];
            let gap = next.start - cur.end;
            if gap > 1e-9 {
                let u = (t - cur.end) / gap;
                cur.ln_feel + (next.ln_feel - cur.ln_feel) * smoothstep(u)
            } else {
                0.5 * (cur.ln_feel + next.ln_feel)
            }
        } else {
            let left = (j > 0 && contiguous(&self.smooth_sections[j - 1], cur))
                .then(|| {
                    let prev = &self.smooth_sections[j - 1];
                    let h = hw(prev, cur);
                    (h > 0.0 && t >= cur.start && (t - cur.start) < h).then(|| {
                        let u = 0.5 + 0.5 * (t - cur.start) / h;
                        prev.ln_feel + (cur.ln_feel - prev.ln_feel) * smoothstep(u)
                    })
                })
                .flatten();
            match left {
                Some(v) => v,
                None if j + 1 < len && contiguous(cur, &self.smooth_sections[j + 1]) => {
                    let next = &self.smooth_sections[j + 1];
                    let h = hw(cur, next);
                    if h > 0.0 && t <= cur.end && (cur.end - t) < h {
                        let u = 0.5 - 0.5 * (cur.end - t) / h;
                        cur.ln_feel + (next.ln_feel - cur.ln_feel) * smoothstep(u)
                    } else {
                        cur.ln_feel
                    }
                }
                None => cur.ln_feel,
            }
        };
        ln_val.exp()
    }

    /// For each beat, the gear its bar asks for: that of the section the bar's middle (between its
    /// first and last beat) is in, so that a section line a few milliseconds off a downbeat does
    /// not put the change off by a whole bar. A bar runs from a beat at position 0 to the one
    /// before the next; the beats before the first such beat are a bar of their own. Empty for a
    /// chart with no beats.
    fn bar_gears(&self, section_slow: &[bool], song_slow: bool) -> Vec<bool> {
        let beats = &self.beats;
        let mut out = Vec::with_capacity(beats.len());
        let mut start = 0;
        while start < beats.len() {
            let end = (start + 1..beats.len())
                .find(|&k| beats[k].pos == 0)
                .unwrap_or(beats.len());
            let middle = (beats[start].t + beats[end - 1].t) / 2.0;
            let gear = if section_slow.is_empty() {
                song_slow
            } else {
                let j = self
                    .sections
                    .partition_point(|s| s.start <= middle)
                    .saturating_sub(1);
                section_slow[j]
            };
            out.extend(std::iter::repeat_n(gear, end - start));
            start = end;
        }
        out
    }

    /// The index of the meter segment that owns song time `t`: the last that starts at or before
    /// it, the first for a time before the song.
    fn meter_index(&self, t: f64) -> usize {
        self.meter_segments
            .partition_point(|s| s.start <= t)
            .saturating_sub(1)
    }

    /// The meter segment that owns song time `t`. There is always one.
    fn meter_at(&self, t: f64) -> &MeterSeg {
        &self.meter_segments[self.meter_index(t)]
    }

    /// Whether the anticipation fits the chart: every value is 0 to 1, and there is none or one
    /// for each frame of the loudness curve. The first thing wrong is the error.
    fn check_anticipation(&self) -> Result<(), String> {
        if !self
            .anticipation
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err("chart has an anticipation value out of 0 to 1".into());
        }
        if !self.anticipation.is_empty() && self.anticipation.len() != self.curves.loudness.len() {
            return Err("chart has an anticipation of the wrong length".into());
        }
        // Nothing is announced where no section comes after another.
        if self.sections.len() < 2 && self.anticipation.iter().any(|&v| v != 0.0) {
            return Err("chart has an anticipation but fewer than two sections".into());
        }
        Ok(())
    }

    /// Whether the loudness fields fit the chart: a loudness for each section, none under 0, the
    /// percentile 0 to 1, and silent spans that are in order, finite and not empty. The first thing
    /// wrong is the error.
    fn check_loudness(&self) -> Result<(), String> {
        if self.section_loudness_lu.len() != self.sections.len() {
            return Err("chart has a section loudness of the wrong length".into());
        }
        if !self
            .section_loudness_lu
            .iter()
            .all(|v| v.is_finite() && *v >= 0.0)
        {
            return Err("chart has a section loudness that is not a number or is negative".into());
        }
        if !(self.loudness_p10.is_finite() && (0.0..=1.0).contains(&self.loudness_p10)) {
            return Err("chart has a loudness percentile out of 0 to 1".into());
        }
        let mut end = 0.0;
        for &[a, b] in &self.silent_spans {
            if !(a.is_finite() && b.is_finite() && end <= a && a < b) {
                return Err("chart has silent spans that are not in order".into());
            }
            end = b;
        }
        Ok(())
    }

    /// Whether the kick rolls fit the chart: every number finite, each roll with a start of 0 or
    /// later before its end, 2 to 4 times the beat, at a rate above 0 (both the grid's and the
    /// measured one) and a strength of 0 to 1, in order of start. The first thing wrong is the
    /// error.
    fn check_kick_rolls(&self) -> Result<(), String> {
        let mut last = 0.0;
        for (i, r) in self.kick_rolls.iter().enumerate() {
            let fine = [r.start, r.end, r.bpm, r.measured_bpm, r.strength]
                .iter()
                .all(|v| v.is_finite())
                && r.start >= 0.0
                && r.start < r.end
                && (2..=4).contains(&r.k)
                && r.bpm > 0.0
                && r.measured_bpm > 0.0
                && (0.0..=1.0).contains(&r.strength);
            if !fine {
                return Err(format!("kick roll {i} is not usable: {r:?}"));
            }
            if r.start < last {
                return Err(format!("kick roll {i} is out of order"));
            }
            last = r.start;
        }
        Ok(())
    }

    /// This chart of an older layout (version 4 and under) with what the version 5 layout adds,
    /// made from what the chart has: no section loudness (0 LU, nothing reads it), the percentile
    /// of its curve over the frames that are not 0 (the curve's own floor), and the silent spans
    /// where the curve is 0.
    fn with_frozen_loudness(mut self) -> Self {
        self.section_loudness_lu = vec![0.0; self.sections.len()];
        let mut heard: Vec<f64> = self
            .curves
            .loudness
            .iter()
            .copied()
            .filter(|&v| v > 0.0)
            .collect();
        heard.sort_by(f64::total_cmp);
        self.loudness_p10 = chart_analyzer::np::percentile(&heard, 10.0);
        let hop = self.curves.hop;
        self.silent_spans = if hop > 0.0 {
            // A run of 0 is a silent span only if it lasts the S weighting's time constant: a
            // single frame's dip is not silence.
            let least = chart_analyzer::loudness::S_WEIGHTING_S;
            let mut spans: Vec<[f64; 2]> = vec![];
            let mut start: Option<usize> = None;
            let mut keep = |a: usize, b: usize| {
                let [t0, t1] = [a as f64 * hop, b as f64 * hop];
                if t1 - t0 >= least {
                    spans.push([t0, t1]);
                }
            };
            for (i, &v) in self.curves.loudness.iter().enumerate() {
                match (v > 0.0, start) {
                    (false, None) => start = Some(i),
                    (true, Some(a)) => {
                        keep(a, i);
                        start = None;
                    }
                    _ => {}
                }
            }
            if let Some(a) = start {
                keep(a, self.curves.loudness.len());
            }
            spans
        } else {
            vec![]
        };
        self
    }

    /// Whether every number the lookups read is finite, and the lists they search by time are in
    /// order (`partition_point` needs that): the curves and their hop, the beats' strength and
    /// confidence, the sections, the streams and the lead. The first thing wrong is the error.
    fn check_numbers(&self) -> Result<(), String> {
        let c = &self.curves;
        let curves = [
            &c.loudness,
            &c.brightness,
            &c.percussive,
            &c.beat_conf,
            &c.feel,
            &c.harmonic_change,
            &c.note_density,
            &c.swell,
            &c.drum_weight,
        ];
        if !curves.iter().all(|v| v.iter().all(|x| x.is_finite())) {
            return Err("chart has a curve value that is not a number".into());
        }
        let any_curve = curves.iter().any(|v| !v.is_empty());
        if !c.hop.is_finite() || (any_curve && c.hop <= 0.0) {
            return Err("chart has a curve hop that is not a positive number".into());
        }
        if !(self.meter_confidence.is_finite() && self.song_feel.is_finite()) {
            return Err("chart has a value that is not a number".into());
        }
        if !self
            .beats
            .iter()
            .all(|b| b.strength.is_finite() && b.confidence.is_finite())
        {
            return Err("chart has a beat with a strength that is not a number".into());
        }
        // The sections are in order and do not overlap, which the work of making a chart from them
        // counts on: each reads its own part of the curves and the beats.
        let mut section_end = f64::NEG_INFINITY;
        for (i, s) in self.sections.iter().enumerate() {
            let all = [
                s.start,
                s.end,
                s.label,
                s.energy,
                s.repeat,
                s.confidence,
                s.rank,
            ];
            if !all.iter().all(|v| v.is_finite()) {
                return Err(format!("section {i} has a value that is not a number"));
            }
            if s.start < section_end {
                return Err(format!("section {i} is not in order"));
            }
            section_end = s.end.max(s.start);
        }
        for (i, s) in self.song.iter().enumerate() {
            if !(s.start.is_finite()
                && s.end.is_finite()
                && s.level.is_finite()
                && 0.0 <= s.start
                && s.start <= s.end)
            {
                return Err(format!("song section {i} is not usable"));
            }
        }
        for (k, stream) in self.streams.iter().enumerate() {
            let mut before = f64::NEG_INFINITY;
            for &(t, strength) in stream {
                if !(t.is_finite() && strength.is_finite() && t >= before) {
                    return Err(format!("stream {k} is not in order or not a number"));
                }
                before = t;
            }
        }
        let mut before = f64::NEG_INFINITY;
        for l in &self.lead {
            if !(l.start.is_finite() && l.end.is_finite() && l.start >= before) {
                return Err("chart has a lead that is not in order or not a number".into());
            }
            before = l.start;
        }
        Ok(())
    }

    /// Whether the meter segments fit the chart, so that every lookup is defined: some, from 0, in
    /// order with no gap and each with a length (but for the segment of a song with nothing in
    /// it), of 2 to 7 beats to the bar and a beat of a length in quarter notes; the beats finite,
    /// in order, inside the song and each at a position in the bar of its segment; a new meter
    /// starting on a downbeat; the sections inside the song. The first thing wrong is the error.
    fn check_meter(&self) -> Result<(), String> {
        self.check_numbers()?;
        let segs = &self.meter_segments;
        let (Some(first), Some(last)) = (segs.first(), segs.last()) else {
            return Err("no meter segments".into());
        };
        if !self.beats_per_bar.is_finite() {
            return Err("beats per bar is not a number".into());
        }
        let empty_song =
            segs.len() == 1 && self.beats.is_empty() && self.sections.is_empty() && last.end == 0.0;
        if first.start != 0.0 {
            return Err(format!(
                "the meter segments start at {}, not 0",
                first.start
            ));
        }
        for (i, s) in segs.iter().enumerate() {
            let fine = s.start.is_finite()
                && s.end.is_finite()
                && (s.end > s.start || (empty_song && s.end == s.start))
                && (0.0..=1.0).contains(&s.confidence)
                && (2..=7).contains(&s.beats_per_bar)
                && s.beat_quarter_num > 0
                && s.beat_quarter_den > 0
                && (i == 0 || s.start == segs[i - 1].end);
            if !fine {
                return Err(format!("meter segment {i} is not usable: {s:?}"));
            }
        }
        let mut before = f64::NEG_INFINITY;
        for (i, b) in self.beats.iter().enumerate() {
            let owner = self.meter_at(b.t);
            if !(b.t.is_finite() && b.t > before && (0.0..=last.end).contains(&b.t)) {
                return Err(format!(
                    "beat {i} (at {}) is out of order or outside the song",
                    b.t
                ));
            }
            if b.pos < 0 || b.pos >= i64::from(owner.beats_per_bar) {
                return Err(format!("beat {i} is at position {} in its bar", b.pos));
            }
            before = b.t;
        }
        for (i, s) in segs.iter().enumerate().skip(1) {
            let downbeat = self
                .beats
                .binary_search_by(|b| b.t.total_cmp(&s.start))
                .is_ok_and(|k| self.beats[k].pos == 0);
            if !downbeat {
                return Err(format!(
                    "meter segment {i} starts at {}, no downbeat",
                    s.start
                ));
            }
        }
        for (i, s) in self.sections.iter().enumerate() {
            if !(s.start.is_finite()
                && s.end.is_finite()
                && 0.0 <= s.start
                && s.start <= s.end
                && s.end <= last.end)
            {
                return Err(format!("section {i} is outside the song"));
            }
        }
        Ok(())
    }

    /// The sections of the song, for a readout.
    pub fn sections(&self) -> Vec<crate::InspectSection> {
        self.sections
            .iter()
            .map(|s| crate::InspectSection {
                start: s.start,
                end: s.end,
                label: crate::inspect::label_name(s.label),
                energy: s.energy as f32,
            })
            .collect()
    }

    /// Collect musical events whose song time lies in `[start, end]`, sorted by time.
    ///
    /// Used by rhythm-lookahead scenes (e.g. falling buildings that land on the beat).
    pub fn events_in(&self, start: f64, end: f64, out: &mut Vec<ChartEvent>) {
        out.clear();
        if end < start {
            return;
        }
        // Beats (primary pulse / kick grid).
        let b0 = self.beats.partition_point(|b| b.t < start);
        for b in &self.beats[b0..] {
            if b.t > end {
                break;
            }
            out.push(ChartEvent {
                time: b.t as f32,
                strength: b.strength.clamp(0.0, 1.0) as f32,
                kind: ChartEventKind::Beat,
            });
        }
        // Percussive onset streams: 0 = low (kick), 1 = mid (snare), 2 = high (hat).
        const STREAM_KINDS: [(usize, ChartEventKind); 3] = [
            (0, ChartEventKind::Low),
            (1, ChartEventKind::Mid),
            (2, ChartEventKind::High),
        ];
        for (idx, kind) in STREAM_KINDS {
            let stream = &self.streams[idx];
            let i0 = stream.partition_point(|&(t, _)| t < start);
            for &(t, s) in &stream[i0..] {
                if t > end {
                    break;
                }
                out.push(ChartEvent {
                    time: t as f32,
                    strength: s.clamp(0.0, 1.0) as f32,
                    kind,
                });
            }
        }
        // Section starts act as major accents / landmarks.
        let s0 = self.sections.partition_point(|s| s.start < start);
        for sec in &self.sections[s0..] {
            if sec.start > end {
                break;
            }
            out.push(ChartEvent {
                time: sec.start as f32,
                strength: sec.energy.clamp(0.5, 1.0) as f32,
                kind: ChartEventKind::Accent,
            });
        }
        out.sort_by(|a, b| a.time.total_cmp(&b.time));
    }

    /// How long the song is as the chart knows it, in seconds: where its last section ends, else
    /// its last beat; 0 for a chart with neither.
    pub fn length(&self) -> f64 {
        let beat = self.beats.last().map_or(0.0, |b| b.t);
        self.sections.last().map_or(beat, |s| s.end)
    }

    /// How many beats the scenes count as one over most of the song's heard time: 2 or 3 where the
    /// grid is fast but feels slow (see [`feels_slow`]), so a scene that follows the beat does not
    /// flash at twice the pace the ear takes; 1 for every other song, and for a chart that has no
    /// `feel`. A section can be shown at another pace than the song (see
    /// `SectionFacts::visual_pace_divisor`).
    pub fn visual_pace_divisor(&self) -> u32 {
        self.visual_pace_divisor.max(1)
    }

    /// The chart at song time `t` (seconds).
    pub fn at(&self, t: f64) -> ChartState {
        let mut state = ChartState {
            beats_per_bar: self.beats_per_bar,
            meter_confidence: self.meter_confidence,
            motion_octave: self.motion_octave,
            tempo_confidence: self.tempo_confidence,
            drum_weight: self.drum_weight.clamp(0.0, 1.0),
            lra: self.lra,
            drum_local: Some(self.drum_at(t)),
            roll: self.roll_at(t),
            visual_pace_divisor: self.visual_pace_divisor(),
            visual_pace_slow: self.visual_pace_slow,
            ..ChartState::default()
        };
        self.beats_at(t, &mut state);
        self.section_at(t, &mut state);
        for (i, events) in self.streams.iter().enumerate() {
            state.events[i] = envelope(events, t, EVENT_DECAY[i]);
            state.latest[i] = latest_onset(events, t);
        }
        if let Some(lead) = span_at(&self.lead, t, |l| (l.start, l.end)) {
            state.lead = lead.stream;
            if lead.stream > 0.0 {
                state.lead_event = state.events[lead.stream as usize - 1];
            }
        }
        let c = &self.curves;
        state.loudness = curve(&c.loudness, c.hop, t);
        state.audible = audible_of(state.loudness, self.loudness_p10);
        state.audible_smooth = (!self.audible_smooth.is_empty())
            .then(|| curve(&self.audible_smooth, c.hop, t).clamp(0.0, 1.0));
        state.section_feel_smooth = self.section_feel_smooth_at(t);
        state.silent = silent(&self.silent_spans, t);
        state.brightness = curve(&c.brightness, c.hop, t);
        state.percussive = curve(&c.percussive, c.hop, t);
        state.pulse = curve(&c.beat_conf, c.hop, t);
        state.anticipation = if self.sections.len() < 2 {
            0.0
        } else {
            curve(&self.anticipation, c.hop, t)
        };
        if !c.feel.is_empty() {
            state.feel = curve(&c.feel, c.hop, t);
            state.song_feel = self.song_feel;
        }
        state
    }

    /// How far inside a kick roll `t` is: 1 within a roll, rising from 0 over [`ROLL_RAMP`] at
    /// its start and falling to 0 over the same at its end (a smoothstep each, so a roll shorter
    /// than two ramps never reaches 1); where rolls overlap, the highest. The rolls' own hit
    /// rate is not in it, so what a scene draws from it cannot flash faster than the ramp.
    fn roll_at(&self, t: f64) -> f64 {
        let smoothstep = |x: f64| {
            let x = x.clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        self.kick_rolls
            .iter()
            .map(|r| smoothstep((t - r.start) / ROLL_RAMP) * smoothstep((r.end - t) / ROLL_RAMP))
            .fold(0.0, f64::max)
    }

    /// This chart with these kick rolls, for the tests of other modules.
    #[cfg(test)]
    pub(crate) fn with_kick_rolls(mut self, rolls: Vec<KickRoll>) -> Self {
        self.kick_rolls = rolls;
        self
    }

    /// Whether `t` is inside a kick roll, `[start, end)`: what the lab shows (its
    /// `roll` column), a step where [`ChartState::roll`] is a ramp.
    pub fn in_roll(&self, t: f64) -> bool {
        self.kick_rolls.iter().any(|r| r.start <= t && t < r.end)
    }

    /// The beat clock, the tempo, the bar and the beats to the bar at `t`. The beat is counted in
    /// quarter notes (a beat adds its own length, so a steady 7/8 at 120 quarter notes a minute
    /// runs at 2 a second), the tempo is the quarter notes over the time they took, and the bar
    /// and the beats to it are the grid of the segment the beat is in.
    fn beats_at(&self, t: f64, state: &mut ChartState) {
        let beats = &self.beats;
        if beats.len() < 2 {
            let seg = self.meter_at(t);
            state.beats_per_bar = f64::from(seg.beats_per_bar);
            state.bar_quarters = f64::from(seg.beats_per_bar) * seg.quarters();
            state.meter_confidence = seg.confidence;
            return;
        }
        let last = beats.len() - 1;
        // The beat at or before `t`, or the first one; the next one bounds the phase.
        let i = beats
            .partition_point(|b| b.t <= t)
            .saturating_sub(1)
            .min(last - 1);
        // The last beat starts a meter of its own: from it on the song is in that meter, which
        // the last interval, measured in the meter before, does not tell. The beat goes on at the
        // tempo of that interval in quarter notes.
        let into_last =
            t >= beats[last].t && self.meter_index(beats[last].t) != self.meter_index(beats[i].t);
        let (a, own, phase) = if into_last {
            let seg = self.meter_at(beats[last].t);
            let seconds_per_quarter =
                (beats[last].t - beats[i].t) / (self.quarter_pos[last] - self.quarter_pos[i]);
            let length = (seconds_per_quarter * seg.quarters()).max(1e-3);
            (&beats[last], last, (t - beats[last].t) / length)
        } else {
            let b = &beats[i + 1];
            (
                &beats[i],
                i,
                (t - beats[i].t) / (b.t - beats[i].t).max(1e-3),
            )
        };
        let seg = self.meter_at(a.t);
        state.beat = self.quarter_pos[own] + phase * seg.quarters();
        state.grid_beat = own as f64 + phase;
        let div = seg_divisor(
            seg.beats_per_bar,
            self.beat_slow.get(own).copied().unwrap_or(false),
        );
        state.visual_pace_divisor = div;
        (state.visual_grid_beat, state.visual_beat) = match (
            self.visual_pace_slow,
            self.visual_beat_pos.get(own),
            self.visual_quarter_pos.get(own),
        ) {
            (true, Some(&vb), Some(&vq)) => {
                let d = f64::from(div);
                (vb + phase / d, vq + phase * seg.quarters() / d)
            }
            _ => (state.grid_beat, state.beat),
        };
        // Tempo over up to 8 beats around now.
        let (lo, hi) = (i.saturating_sub(4), (i + 4).min(last));
        state.bpm = 60.0 * (self.quarter_pos[hi] - self.quarter_pos[lo])
            / (beats[hi].t - beats[lo].t).max(1e-3);
        state.beat_confidence = a.confidence;
        state.beats_per_bar = f64::from(seg.beats_per_bar);
        state.bar_quarters = state.beats_per_bar * seg.quarters();
        state.meter_confidence = seg.confidence;
        state.bar = a.bar as f64 + (a.pos as f64 + phase) / state.beats_per_bar;
    }

    /// Whether the chart says the song has no drums: its drum weight is under one half. A beat of
    /// such a chart is the grid the analysis kept, not a kick that was heard, so a scene that
    /// plays a kick for a beat should not (a kick it heard is a `Low` event).
    pub fn drumless(&self) -> bool {
        self.drum_weight < DRUMLESS_BELOW
    }

    /// The drum weight at song time `t`, 0 to 1: the chart's drum curve (the larger of the song's
    /// weight and the local one) where it has one, else the song's. A chart of version 1 has no
    /// curve and a song weight of 1.
    pub fn drum_at(&self, t: f64) -> f64 {
        let c = &self.curves;
        if c.drum_weight.is_empty() {
            self.drum_weight.clamp(0.0, 1.0)
        } else {
            curve(&c.drum_weight, c.hop, t).clamp(0.0, 1.0)
        }
    }

    fn section_at(&self, t: f64, state: &mut ChartState) {
        let sections = &self.sections;
        if sections.is_empty() {
            return;
        }
        let j = sections.partition_point(|s| s.start <= t).saturating_sub(1);
        let s = &sections[j];
        state.section = j as f64;
        state.section_label = s.label;
        state.section_repeat = s.repeat;
        state.section_energy = s.energy;
        state.section_audible = Some(audible_of(s.energy, self.loudness_p10));
        state.section_feel = self.section_feel.get(j).copied().unwrap_or(0.0);
        state.section_rank = s.rank;
        let next = sections.get(j + 1).unwrap_or(s);
        state.next_label = next.label;
        state.next_energy = next.energy;
        state.later_rise = sections[(j + 1).min(sections.len())..]
            .windows(2)
            .map(|pair| pair[1].energy - pair[0].energy)
            .fold(0.0, f64::max);
        state.section_time = (t - s.start).max(0.0);
        state.section_left = (s.end - t).max(0.0);
        state.section_confidence = s.confidence;
        state.song = Some(Arc::clone(&self.song));
    }
}

/// The sections with their ranks (see `Section::rank`), by time: a section is as high as the
/// share of the song's time spent in quieter sections, plus half that in sections as loud.
fn ranked(mut sections: Vec<Section>) -> Vec<Section> {
    let total: f64 = sections.iter().map(|s| (s.end - s.start).max(0.0)).sum();
    if total <= 0.0 {
        return sections;
    }
    let spans: Vec<(f64, f64)> = sections
        .iter()
        .map(|s| (s.energy, (s.end - s.start).max(0.0)))
        .collect();
    for s in &mut sections {
        let below: f64 = spans
            .iter()
            .filter(|(e, _)| *e < s.energy)
            .map(|(_, d)| d)
            .sum();
        let same: f64 = spans
            .iter()
            .filter(|(e, _)| *e == s.energy)
            .map(|(_, d)| d)
            .sum();
        s.rank = (below + 0.5 * same) / total;
    }
    sections
}

/// Decodes `T` from the whole of `bytes`.
fn decode_whole<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> anyhow::Result<T> {
    let (value, consumed) = bincode_serde::decode_from_slice::<T, _>(bytes, feed_config())?;
    anyhow::ensure!(consumed == bytes.len(), "chart has trailing bytes");
    Ok(value)
}

/// The rhythm the scenes get: the beats come from the song's chart and from nothing else.
///
/// A chart with beats gives the tempo, beat and confidence. A chart without beats (the whole
/// song was heard and has no steady pulse) is the verdict: no tempo, no beat, no confidence.
/// Without a chart (being made, failed, or an online track) there is no beat either: the live
/// tracker's guesses are often off by half or double, and scenes move on what is heard instead
/// (its onsets as hits, its levels, how fast the music feels). Its levels and onsets always
/// stay.
pub fn trusted_rhythm(live: Rhythm, chart: Option<&ChartState>) -> Rhythm {
    let Some(chart) = chart else {
        return Rhythm {
            bpm: 0.0,
            beat: 0.0,
            confidence: 0.0,
            ..live
        };
    };
    if chart.bpm > 0.0 {
        Rhythm {
            bpm: chart.bpm,
            beat: chart.beat,
            confidence: chart.beat_confidence,
            ..live
        }
    } else {
        Rhythm {
            bpm: 0.0,
            beat: 0.0,
            confidence: 0.0,
            ..live
        }
    }
}

/// The span that contains `t`, if any (spans are sorted and do not overlap).
fn span_at<T>(spans: &[T], t: f64, range: impl Fn(&T) -> (f64, f64)) -> Option<&T> {
    let i = spans.partition_point(|s| range(s).0 <= t).checked_sub(1)?;
    let span = &spans[i];
    (t < range(span).1).then_some(span)
}

/// The onsets at or before `t` counted, and the last of them.
fn latest_onset(events: &[(f64, f64)], t: f64) -> LatestOnset {
    let count = events.partition_point(|e| e.0 <= t);
    match count.checked_sub(1) {
        Some(i) => LatestOnset {
            count,
            time: events[i].0,
            strength: events[i].1,
        },
        None => LatestOnset::default(),
    }
}

/// The strongest of the recent onsets, each fading by `decay` seconds.
fn envelope(events: &[(f64, f64)], t: f64, decay: f64) -> f64 {
    let end = events.partition_point(|e| e.0 <= t);
    events[..end]
        .iter()
        .rev()
        .take_while(|e| t - e.0 < 6.0 * decay)
        .map(|&(at, strength)| strength * (-(t - at) / decay).exp())
        .fold(0.0, f64::max)
}

/// A curve sampled every `hop` seconds, linearly between samples.
fn curve(values: &[f64], hop: f64, t: f64) -> f64 {
    if values.is_empty() || !(hop > 0.0 && hop.is_finite()) || !t.is_finite() {
        return 0.0;
    }
    let x = (t / hop).max(0.0);
    let i = (x as usize).min(values.len() - 1);
    let j = (i + 1).min(values.len() - 1);
    let f = (x - i as f64).clamp(0.0, 1.0);
    values[i] * (1.0 - f) + values[j] * f
}

/// How much is heard, 0 to 1: the `loudness` (0 at and under the song's gate) over `p10`, the
/// loudness from which the song counts as fully heard (its 10th percentile above the gate). Where
/// there is no such percentile (`p10` is 0: the whole song is one loudness, or nothing is above
/// the gate) the music is heard in full wherever it is over the gate, and not at all under it.
pub fn audible_of(loudness: f64, p10: f64) -> f64 {
    if !loudness.is_finite() || loudness <= 0.0 || !p10.is_finite() {
        0.0
    } else if p10 > 0.0 {
        (loudness / p10).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Whether `t` is in one of the silent spans of the chart (`[start, end)`, in order).
fn silent(spans: &[[f64; 2]], t: f64) -> bool {
    let j = spans.partition_point(|s| s[0] <= t);
    j > 0 && t < spans[j - 1][1]
}

/// The stable identity used to associate a feed chart with a player's item.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChartItem {
    LibraryTrack { library_id: String, track: String },
    IndependentFile { path: String },
}

/// The whole audio of a track that is no file here, as a streamed track's player downloads it:
/// what [`ChartFollower`] analyses once all of it is there. It should not keep the audio: the
/// player owns it, and once the player lets it go it is lost.
pub trait WholeAudio: fmt::Debug + Send + Sync {
    /// Which audio this is: the same for every handle of it, another for another download of
    /// the same track.
    fn id(&self) -> u64;
    /// How far the audio is.
    fn whole(&self) -> Whole;
    /// The file name extension its format goes by, a hint for the probe.
    fn extension(&self) -> Option<String>;
}

/// How far a [`WholeAudio`] is.
pub enum Whole {
    /// Some of it is still to come.
    Pending,
    /// All of it is there: a reader of it from its start.
    Ready(Box<dyn MediaSource>),
    /// It never will be, as when its download failed or stopped, or the player let it go.
    Lost,
}

/// Where the current chart comes from.
#[derive(Debug, Clone, Default)]
pub enum ChartSource {
    #[default]
    None,
    LocalFile {
        path: PathBuf,
        fsio: Option<Arc<FsIo>>,
        /// The semantic prior the chart is made with (`None`: the signal alone).
        prior: Option<chart_analyzer::SemanticPrior>,
        /// Names the prior the chart was made with: the content of the file as the analysis took
        /// it and the prior, its model and its configuration. Empty for no prior. A chart kept
        /// under another key is not reused: a track whose semantic record was upgraded gets a
        /// new chart, not the old one of the signal alone.
        prior_key: String,
    },
    /// A track this device's player streams: `id` names the track (the same for every download
    /// of it), `audio` is the player's download of it, once the player has one.
    Stream {
        id: String,
        audio: Option<Arc<dyn WholeAudio>>,
    },
    Remote {
        item: ChartItem,
        chart: Option<Arc<Chart>>,
    },
    RemoteWithoutItem,
}

impl ChartSource {
    pub(crate) fn same_item(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) => true,
            (
                Self::LocalFile {
                    path: current_path,
                    fsio: current_fsio,
                    prior_key: current_key,
                    ..
                },
                Self::LocalFile {
                    path: next_path,
                    fsio: next_fsio,
                    prior_key: next_key,
                    ..
                },
            ) => {
                current_path == next_path
                    && current_key == next_key
                    && match (current_fsio, next_fsio) {
                        (Some(current), Some(next)) => Arc::ptr_eq(current, next),
                        (None, None) => true,
                        _ => false,
                    }
            }
            (Self::Stream { id: current, .. }, Self::Stream { id: next, .. }) => current == next,
            (Self::Remote { item: current, .. }, Self::Remote { item: next, .. }) => {
                current == next
            }
            (Self::RemoteWithoutItem, Self::RemoteWithoutItem) => true,
            _ => false,
        }
    }

    /// Whether `other` is the same local file as this one, whatever prior each was made with: the
    /// two differ at most in `prior`/`prior_key`, so a chart of one is a chart of the other that
    /// only the prior's choices separate (an upgrade of the semantic record, say).
    pub(crate) fn same_file(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::LocalFile {
                    path: a, fsio: fa, ..
                },
                Self::LocalFile {
                    path: b, fsio: fb, ..
                },
            ) => {
                a == b
                    && match (fa, fb) {
                        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                        (None, None) => true,
                        _ => false,
                    }
            }
            _ => false,
        }
    }

    /// The name of the song this device's player plays, which its seed is made from: the
    /// file's path, or the streamed track's id. None for a song that is not a file or stream.
    pub(crate) fn song_name(&self) -> Option<String> {
        match self {
            Self::LocalFile { path, .. } if !path.as_os_str().is_empty() => {
                Some(path.display().to_string())
            }
            Self::Stream { id, .. } if !id.is_empty() => Some(id.clone()),
            _ => None,
        }
    }

    /// The source without a stream's audio, which the follower takes from the playback as it
    /// comes: as the follower holds it and as it is kept with its chart (see [`KeptChart`]).
    fn kept(&self) -> Self {
        match self {
            Self::Stream { id, .. } => Self::Stream {
                id: id.clone(),
                audio: None,
            },
            source => source.clone(),
        }
    }

    pub(crate) fn is_remote(&self) -> bool {
        matches!(self, Self::Remote { .. } | Self::RemoteWithoutItem)
    }
}

/// Where the player is, as it last said.
#[derive(Debug, Clone, Default)]
pub struct Playback {
    pub source: ChartSource,
    /// How often the file changed, to tell one song from the next.
    pub generation: u64,
    pub position: Duration,
    pub playing: bool,
    /// When the position was reported.
    pub at: Option<Instant>,
}

/// The song time shown, following the player's reports smoothly.
#[derive(Default)]
pub struct SongClock {
    shown: Option<f64>,
    last: Option<Instant>,
    /// Whether the last tick found the music playing: a tick that finds it playing after one that
    /// did not is the first of a new stretch and shows the reported time as it is.
    was_playing: bool,
}

impl SongClock {
    /// The song time at `now`. While the music plays, within [`SEEK_THRESHOLD`] of the reported
    /// time and looked at less than that long ago, it runs at the wall clock's pace and closes
    /// [`CLOCK_PULL`] of the gap per 1/60 s (so at any frame rate the same share per second).
    /// Otherwise it is the reported time: a seek or a new track, while paused (a seek then shows
    /// where it went), and on playing again after a pause. The pause is a tick that found the
    /// music not playing, not a gap between ticks: a paused worker looks at the clock every 50 ms,
    /// and the first frame after it must be where the music is, whatever was shown.
    pub fn tick(&mut self, playback: &Playback, now: Instant) -> f64 {
        self.tick_with(playback, now, CLOCK_PULL)
    }

    /// [`tick`](Self::tick) with `pull` in place of [`CLOCK_PULL`]: the law the fit of `CLOCK_PULL`
    /// scores, the very code of the player's clock. `tick` is this with
    /// `CLOCK_PULL`; `tests::tick_is_tick_with_the_pull_constant` holds it.
    #[doc(hidden)]
    pub fn tick_with(&mut self, playback: &Playback, now: Instant, pull: f64) -> f64 {
        let Some(at) = playback.at else {
            return 0.0;
        };
        let mut reported = playback.position.as_secs_f64();
        if playback.playing {
            reported += now.saturating_duration_since(at).as_secs_f64();
        }
        let shown = match (self.shown, self.last) {
            (Some(shown), Some(last))
                if playback.playing
                    && self.was_playing
                    && now.saturating_duration_since(last).as_secs_f64() <= SEEK_THRESHOLD
                    && (reported - shown).abs() <= SEEK_THRESHOLD =>
            {
                let step = now.saturating_duration_since(last).as_secs_f64();
                let ahead = shown + step;
                ahead + (reported - ahead) * (1.0 - (1.0 - pull).powf(60.0 * step))
            }
            _ => reported,
        };
        self.shown = Some(shown);
        self.last = Some(now);
        self.was_playing = playback.playing;
        shown
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The chart of the file followed last, kept by a follower that goes for the next one: the
/// visualizer stops (it is closed) and starts again on the same song, which is not analysed again.
/// The source is the local file it was made for, so the same path through another filesystem does
/// not get it.
pub type KeptChart = Arc<Mutex<Option<(ChartSource, Arc<Chart>)>>>;

/// The chart of the file that plays, made off the render thread, and the song time.
///
/// On a new file it starts analysing it in a thread of its own and drops the analysis of the
/// file before, which stops at its next decoded packet; a burst of track changes thus leaves
/// one analysis running for long. Without a chart the caller falls back on the live tracker.
pub struct ChartFollower {
    source: ChartSource,
    chart: Option<Arc<Chart>>,
    /// What `chart` was made for: the source it was installed under (`None` with no chart). It
    /// differs from `source` while an upgrade is not there yet, or after one failed, and it is
    /// what the chart is kept under.
    chart_source: Option<ChartSource>,
    /// How many charts have arrived: which one `chart` is, for what is made from it.
    arrivals: u64,
    loading: Option<Receiver<Option<Chart>>>,
    /// Whether the analysis running is an upgrade of the chart shown (the same file, another
    /// prior): the chart stays until the new one arrives, and stays if it fails.
    upgrading: bool,
    /// Stops the running analysis, if any.
    cancel: Option<Arc<AtomicBool>>,
    /// The id of the download of the streamed song that was analysed (or found lost), not to be
    /// analysed again: another download of the song may come, as when the track loads again.
    analysed_audio: Option<u64>,
    clock: SongClock,
    /// The song time of the last tick.
    time: f64,
    /// Where the chart is kept when the follower goes, and found by the next one.
    kept: KeptChart,
}

impl ChartFollower {
    pub fn new(kept: KeptChart) -> Self {
        Self {
            source: ChartSource::None,
            chart: None,
            chart_source: None,
            arrivals: 0,
            loading: None,
            upgrading: false,
            cancel: None,
            analysed_audio: None,
            clock: SongClock::default(),
            time: 0.0,
            kept,
        }
    }

    /// The chart at the song time of `now`, if the playing file has one (and it has loaded).
    pub fn tick(&mut self, playback: &Playback, now: Instant) -> Option<ChartState> {
        if !self.source.same_item(&playback.source) {
            // Without a stream's audio: the follower takes it from the playback each tick.
            // The same file under another prior: the chart shown stays, and so does the clock,
            // until the chart made with the new prior arrives. An analysis of the old prior that
            // is still running is dropped (its result is never taken).
            let upgrade = self.chart.is_some() && self.source.same_file(&playback.source);
            self.source = playback.source.kept();
            if !upgrade {
                self.chart = None;
                self.chart_source = None;
                self.clock.reset();
            }
            self.cancel_analysis();
            self.upgrading = upgrade;
            self.analysed_audio = None;
            let kept = self
                .kept
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .filter(|(source, _)| self.source.same_item(source));
            if let Some((_, chart)) = kept {
                if let Some(name) = self.source.song_name() {
                    info!("The chart of {name} was kept");
                }
                self.chart = Some(chart);
                self.chart_source = Some(self.source.kept());
                self.arrivals += 1;
                self.upgrading = false;
            } else if let ChartSource::LocalFile {
                fsio: Some(fsio),
                path,
                prior,
                ..
            } = &self.source
                && !path.as_os_str().is_empty()
            {
                self.loading = Some(self.analyse(Analysis::File {
                    fsio: Arc::clone(fsio),
                    path: path.clone(),
                    prior: prior.clone(),
                }));
            }
        }
        self.analyse_stream(&playback.source);
        if let ChartSource::Remote {
            item: _,
            chart: Some(chart),
        } = &playback.source
            && self.source.same_item(&playback.source)
            && self
                .chart
                .as_ref()
                .is_none_or(|have| !Arc::ptr_eq(have, chart))
        {
            // A chart for the same item that is not the one shown (the feed sent a cold chart
            // first, then the upgraded one) takes its place.
            self.chart = Some(Arc::clone(chart));
            self.chart_source = Some(self.source.kept());
            self.arrivals += 1;
        }
        let mut arrived = false;
        if let Some(receiver) = &self.loading {
            match receiver.try_recv() {
                Ok(chart) => {
                    arrived = chart.is_some();
                    self.arrivals += u64::from(arrived);
                    // A failed upgrade keeps the chart of the old prior.
                    if arrived || !self.upgrading {
                        self.chart = chart.map(Arc::new);
                        self.chart_source = self.chart.as_ref().map(|_| self.source.kept());
                    }
                    self.upgrading = false;
                    self.loading = None;
                }
                Err(TryRecvError::Disconnected) => self.loading = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let t = self.clock.tick(playback, now);
        self.time = t;
        if arrived && let Some(name) = self.source.song_name() {
            // Until now the live tracker had the beats.
            info!("The chart of {name} took over at {t:.1} s");
        }
        self.chart.as_ref().map(|chart| chart.at(t))
    }

    /// Starts analysing the download of the streamed song followed, once all of it is there,
    /// unless there is a chart or an analysis already. `source` is the player's: the download it
    /// has now, which may come after the song (the player had none yet) and change during it
    /// (the track loaded again).
    fn analyse_stream(&mut self, source: &ChartSource) {
        if self.chart.is_some() || self.loading.is_some() || !self.source.same_item(source) {
            return;
        }
        let ChartSource::Stream {
            id,
            audio: Some(audio),
        } = source
        else {
            return;
        };
        if self.analysed_audio == Some(audio.id()) {
            return;
        }
        match audio.whole() {
            Whole::Pending => {}
            Whole::Lost => {
                info!("The audio of {id} cannot be analysed: its download did not finish");
                self.analysed_audio = Some(audio.id());
            }
            Whole::Ready(reader) => {
                self.analysed_audio = Some(audio.id());
                self.loading = Some(self.analyse(Analysis::Source {
                    reader,
                    extension: audio.extension(),
                    name: id.clone(),
                }));
            }
        }
    }

    /// The sections of the chart, once there is one (else none).
    pub fn sections(&self) -> Vec<crate::InspectSection> {
        self.chart
            .as_ref()
            .map(|chart| chart.sections())
            .unwrap_or_default()
    }

    /// The chart of the file or stream that plays, once there is one, with the number of its
    /// arrival, and the song's name (see [`Self::song_name`]).
    pub fn chart(&self) -> Option<(u64, Arc<Chart>, String)> {
        let chart = self.chart.as_ref()?;
        let name = self.song_name()?;
        Some((self.arrivals, Arc::clone(chart), name))
    }

    /// The name of the file or stream followed, which the song's seed is made from: the file's
    /// path or the stream's id. None for a song that is neither (or a file of an empty path).
    pub fn song_name(&self) -> Option<String> {
        self.source.song_name()
    }

    /// The song time of the last [`Self::tick`], with or without a chart.
    pub fn song_time(&self) -> f64 {
        self.time
    }

    /// Stops the running analysis and forgets it.
    fn cancel_analysis(&mut self) {
        self.loading = None;
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Starts an analysis; the chart (none if it failed) comes over the receiver.
    fn analyse(&mut self, analysis: Analysis) -> Receiver<Option<Chart>> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        let (sender, receiver) = mpsc::channel();
        let job = move || {
            let start = Instant::now();
            let name = analysis.name();
            let chart = match analysis.run(&cancel) {
                Ok(bundle) => {
                    info!("Analysed {name} in {:.2?}", start.elapsed());
                    Some(Chart::from_bundle_owned(bundle))
                }
                Err(e) if e.downcast_ref::<Cancelled>().is_some() => {
                    info!("Analysis of {name} cancelled");
                    None
                }
                Err(e) => {
                    warn!("Failed to analyse {name}: {e:#}");
                    None
                }
            };
            let _ = sender.send(chart);
        };
        if let Err(e) = thread::Builder::new()
            .name("chart analyzer".into())
            .spawn(job)
        {
            warn!("Failed to start the chart analyzer: {e}");
        }
        receiver
    }
}

impl Drop for ChartFollower {
    /// The visualizer stops: so does the analysis, and the chart is kept for the next follower.
    fn drop(&mut self) {
        info!("The visualizer stopped following the song");
        self.cancel_analysis();
        // Kept under the source the chart was made for, never the one of an upgrade that did not
        // arrive or failed: the old prior's chart must not answer for the new key.
        if let (
            Some(source @ (ChartSource::LocalFile { .. } | ChartSource::Stream { .. })),
            Some(chart),
        ) = (&self.chart_source, &self.chart)
        {
            *self.kept.lock().unwrap_or_else(PoisonError::into_inner) =
                Some((source.clone(), Arc::clone(chart)));
        }
    }
}

/// What an analysis reads: a file, or the whole audio of a stream.
enum Analysis {
    File {
        fsio: Arc<FsIo>,
        path: PathBuf,
        prior: Option<chart_analyzer::SemanticPrior>,
    },
    Source {
        reader: Box<dyn MediaSource>,
        extension: Option<String>,
        name: String,
    },
}

impl Analysis {
    /// The name the log gives it.
    fn name(&self) -> String {
        match self {
            Self::File { path, .. } => path.display().to_string(),
            Self::Source { name, .. } => name.clone(),
        }
    }

    fn run(self, cancel: &AtomicBool) -> anyhow::Result<chart_analyzer::AnalysisBundle> {
        match self {
            Self::File { fsio, path, prior } => chart_analyzer::analyze_file_bundle_with_prior(
                &fsio,
                &path,
                cancel,
                prior.as_ref(),
                &chart_analyzer::Params::default(),
            ),
            Self::Source {
                reader,
                extension,
                name,
            } => chart_analyzer::analyze_source_bundle(reader, extension.as_deref(), &name, cancel),
        }
    }
}

/// A player and a render loop made up, to replay the song clock: the player reports its position
/// every 100 ms (`PROGRESS_INTERVAL`, each report arriving up to `jitter` seconds early or late), the loop
/// ticks the clock `fps` times a second, and the music is paused, seeked and resumed as the test
/// says. Time is a number of seconds from a start; nothing here waits.
#[cfg(test)]
pub(crate) mod clock_replay {
    use super::*;

    /// One tick of the clock.
    #[derive(Clone, Copy, Debug)]
    pub struct Frame {
        pub t: f64,
        pub shown: f64,
        /// What the player's last report says the song time is now (the clock's own target).
        pub reported: f64,
        pub playing: bool,
        /// The last report's position and arrival, as the clock was given them.
        pub position: f64,
        pub at: f64,
    }

    pub struct Player {
        fps: f64,
        jitter: f64,
        start: Instant,
        pub clock: SongClock,
        playback: Playback,
        /// Seconds from the start.
        pub t: f64,
        /// The music's own position is `t + offset` while it plays.
        offset: f64,
        /// The next report to send is number `k`, at `k / 10` seconds.
        k: u64,
        seed: u32,
        /// Reports on their way, in the order they arrive: each is made ahead, with the time it
        /// is going to arrive at (which is before the time it is sent at, when it is early).
        in_flight: Vec<Report>,
        pub frames: Vec<Frame>,
        /// When the report that carried the last seek arrived.
        pub seek_arrival: f64,
        /// How late each report came (negative: early), every one made.
        pub lateness: Vec<f64>,
        /// The reports the clock was given, and on which frame it was given them first.
        pub deliveries: Vec<Delivery>,
    }

    /// A report of the player: the position the song was at when it was sent, and when it arrives.
    #[derive(Clone, Copy, Debug)]
    pub struct Report {
        pub sent: f64,
        pub arrival: f64,
        pub late: f64,
        pub position: f64,
    }

    /// A report on the frame that first saw it (the first with `t >= arrival`).
    #[derive(Clone, Copy, Debug)]
    pub struct Delivery {
        pub report: Report,
        pub frame: usize,
    }

    impl Player {
        pub fn new(fps: f64, jitter: f64) -> Self {
            let start = Instant::now();
            Self {
                fps,
                jitter,
                start,
                clock: SongClock::default(),
                playback: Playback {
                    playing: true,
                    position: Duration::from_secs(10),
                    at: Some(start),
                    ..Playback::default()
                },
                t: 0.0,
                offset: 10.0,
                k: 0,
                seed: 12345,
                in_flight: vec![],
                frames: vec![],
                seek_arrival: 0.0,
                lateness: vec![],
                deliveries: vec![],
            }
        }

        fn instant(&self, t: f64) -> Instant {
            self.start + Duration::from_secs_f64(t)
        }

        fn noise(&mut self) -> f64 {
            self.seed = self
                .seed
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            f64::from(self.seed >> 8) / f64::from(1u32 << 24) * 2.0 - 1.0
        }

        /// Make the reports that can have arrived by `upto`: report `k` is sent at `k / 10` s and
        /// arrives `late` after that, up to `jitter` early or late.
        fn make(&mut self, upto: f64) {
            while self.playback.playing && self.k as f64 / 10.0 - self.jitter <= upto {
                self.make_one();
            }
        }

        fn make_one(&mut self) {
            let sent = self.k as f64 / 10.0;
            let late = self.noise() * self.jitter;
            self.lateness.push(late);
            // Only the very first report cannot come before the start of the replay.
            let arrival = (sent + late).max(0.0);
            self.in_flight.push(Report {
                sent,
                arrival,
                late,
                position: sent + self.offset,
            });
            self.k += 1;
        }

        /// One tick of the clock at the current time.
        pub fn tick(&mut self) -> Frame {
            let t = self.t;
            let due = self.in_flight.iter().filter(|r| r.arrival <= t).count();
            let arrived: Vec<Report> = self.in_flight.drain(..due).collect();
            let frame = self.frames.len();
            self.deliveries
                .extend(arrived.iter().map(|&report| Delivery { report, frame }));
            if let Some(last) = arrived.last() {
                self.playback.position = Duration::from_secs_f64(last.position);
                self.playback.at = Some(self.instant(last.arrival));
            }
            let shown = self.clock.tick(&self.playback, self.instant(t));
            let at = self
                .playback
                .at
                .map_or(0.0, |at| at.duration_since(self.start).as_secs_f64());
            let mut reported = self.playback.position.as_secs_f64();
            if self.playback.playing {
                reported += t - at;
            }
            let frame = Frame {
                t,
                shown,
                reported,
                playing: self.playback.playing,
                position: self.playback.position.as_secs_f64(),
                at,
            };
            self.frames.push(frame);
            frame
        }

        /// Play on for `seconds` of wall time, a frame every `1 / fps`.
        pub fn play(&mut self, seconds: f64) {
            let end = self.t + seconds;
            while self.t + 1.0 / self.fps <= end + 1e-9 {
                self.t += 1.0 / self.fps;
                self.make(self.t);
                self.tick();
            }
        }

        /// The music jumps to `to` now. The reports that have arrived stay as they are; the ones
        /// sent before now and still on their way keep the old place; the ones sent from now on
        /// (made ahead or not yet) say the new one, and the first of them carries the seek.
        pub fn seek(&mut self, to: f64) {
            self.make(self.t);
            self.offset = to - self.t;
            if self.playback.playing {
                let now = self.t;
                for r in self.in_flight.iter_mut().filter(|r| r.sent >= now) {
                    r.position = r.sent + self.offset;
                }
                if !self.in_flight.iter().any(|r| r.sent >= now) {
                    self.make_one();
                }
                let first = self.in_flight.iter().find(|r| r.sent >= now).unwrap();
                assert!(first.arrival > now, "the seek report is still to come");
                self.seek_arrival = first.arrival;
            } else {
                // A seek while paused is reported at once (`set_playback`).
                self.playback.position = Duration::from_secs_f64(to);
                self.playback.at = Some(self.instant(self.t));
            }
        }

        /// Pause now. The loop looks at the clock every `poll` seconds while it waits (0: never).
        pub fn pause(&mut self, seconds: f64, poll: f64) {
            self.make(self.t);
            let here = self.t + self.offset;
            self.playback.playing = false;
            self.playback.position = Duration::from_secs_f64(here);
            self.playback.at = Some(self.instant(self.t));
            self.in_flight.clear();
            let end = self.t + seconds;
            if poll > 0.0 {
                while self.t + poll <= end + 1e-9 {
                    self.t += poll;
                    self.tick();
                }
            }
            self.t = end;
        }

        /// Play again, where the music is (or at `to`, a seek made while it was paused).
        pub fn resume(&mut self, to: Option<f64>) -> Frame {
            let position = to.unwrap_or(self.playback.position.as_secs_f64());
            self.offset = position - self.t;
            self.playback.position = Duration::from_secs_f64(position);
            self.playback.at = Some(self.instant(self.t));
            self.playback.playing = true;
            self.k = (self.t * 10.0).ceil() as u64;
            self.tick()
        }
    }

    /// The clock as it was before the eased clock: 0.1 of the gap a frame whatever the frame rate,
    /// and a tick after a pause is smoothed if it is near enough and soon enough.
    pub fn old_clock(prev: Option<(f64, f64)>, frame: &Frame) -> f64 {
        let reported = frame.position
            + if frame.playing {
                frame.t - frame.at
            } else {
                0.0
            };
        match prev {
            Some((shown, last))
                if frame.playing
                    && frame.t - last <= SEEK_THRESHOLD
                    && (reported - shown).abs() <= SEEK_THRESHOLD =>
            {
                let ahead = shown + (frame.t - last);
                ahead + (reported - ahead) * CLOCK_PULL
            }
            _ => reported,
        }
    }

    /// What the old clock shows on each of `frames` (the same reports the new one was given).
    pub fn old_series(frames: &[Frame]) -> Vec<f64> {
        let mut prev = None;
        frames
            .iter()
            .map(|f| {
                let shown = old_clock(prev, f);
                prev = Some((shown, f.t));
                shown
            })
            .collect()
    }

    /// What the smooth-pull branch of `SongClock::tick` gives on `frame`, after `prev` was shown:
    /// the clock's own pace, then the share of the gap that the frame's time closes.
    pub fn smooth_pull(prev: &Frame, frame: &Frame) -> f64 {
        let step = frame.t - prev.t;
        let ahead = prev.shown + step;
        ahead + (frame.reported - ahead) * (1.0 - (1.0 - CLOCK_PULL).powf(60.0 * step))
    }
}

/// Whether a section of energy `next` lifts over one of energy `prev`: by more than
/// [`CUE_LIFT`]. The cue of the signal layer reads it here.
pub fn lifts(prev: f64, next: f64) -> bool {
    use crate::scene::signals::CUE_LIFT;
    next > prev + CUE_LIFT
}

mod profile;
pub use profile::{KickRollFact, MeterLabel, SectionFacts, SongProfile, TempoState};

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::process as std_process;
    use std::sync::mpsc::channel;

    use super::*;
    use crate::{Visualizer, VisualizerInputs};
    use std::f64::consts::PI;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicU64;

    const CHART: &str = r#"{
        "version": 1, "title": "t", "audio": "/a.wav", "duration": 20,
        "analysis_seconds": 1, "analyzer": "test",
        "tempo": {"bpm": 120, "confidence": 0.9, "feel": 5.0},
        "beats": [
            {"t": 1.0, "bar": 0, "pos": 0, "strength": 1, "confidence": 0.8},
            {"t": 1.5, "bar": 0, "pos": 1, "strength": 1, "confidence": 0.8},
            {"t": 2.0, "bar": 0, "pos": 2, "strength": 1, "confidence": 0.8},
            {"t": 2.5, "bar": 0, "pos": 3, "strength": 1, "confidence": 0.8},
            {"t": 3.0, "bar": 1, "pos": 0, "strength": 1, "confidence": 0.6}
        ],
        "meter": {"beats_per_bar": 4, "confidence": 0.7},
        "sections": [
            {"start": 0, "end": 8, "label": "A", "energy": 0.3, "repeat": 0, "confidence": 1},
            {"start": 8, "end": 20, "label": "B", "energy": 0.9, "repeat": 0, "confidence": 0.6}
        ],
        "streams": {
            "low": {"name": "x", "events": [[1.0, 0.8], [2.0, 0.5]]},
            "mid": {"name": "x", "events": []},
            "high": {"name": "x", "events": []},
            "harmonic": {"name": "x", "events": [[9.0, 1.0]]},
            "phrase": {"name": "x", "events": []}
        },
        "lead": [{"start": 0, "end": 8, "stream": "low"}, {"start": 8, "end": 20, "stream": null}],
        "curves": {"hop": 0.5, "loudness": [0, 1, 0.5], "brightness": [0], "percussive": [0],
                   "beat_conf": [0], "feel": [4, 6]}
    }"#;

    fn chart() -> Chart {
        Chart::from_analysis(serde_json::from_str(CHART).unwrap())
    }

    /// `chart()` as the encoder before the version prefix wrote it (made at d6e7a800c).
    const V1_CHART: &str = concat!(
        "05000000000000f03f0000000000000000f03f9a9999999999e93f000000000000f83f0002000000000000f03f9a9999",
        "999999e93f00000000000000400004000000000000f03f9a9999999999e93f00000000000004400006000000000000f0",
        "3f9a9999999999e93f00000000000008400200000000000000f03f333333333333e33f00000000000010406666666666",
        "66e63f02000000000000000000000000000020400000000000000000333333333333d33f000000000000000000000000",
        "0000f03f9a9999999999c93f00000000000020400000000000003440000000000000f03fcdccccccccccec3f00000000",
        "00000000333333333333e33f666666666666e63f0200000000000000410000803e000000410000a041cdcc4c3f020000",
        "00000000f03f9a9999999999e93f0000000000000040000000000000e03f0000010000000000002240000000000000f0",
        "3f000200000000000000000000000000002040000000000000f03f000000000000204000000000000034400000000000",
        "000000000000000000e03f030000000000000000000000000000f03f000000000000e03f010000000000000000010000",
        "00000000000001000000000000000002000000000000104000000000000018400000000000001440",
    );

    /// `chart()` as the version 2 layout writes it, pinned byte by byte. A change to `Beat`,
    /// `Curves`, `SongSection`, `Section` or `Lead` (or to a field of `Chart`) changes these
    /// bytes and needs a version bump with a frozen copy of this layout, as `ChartV1` is.
    const V2_CHART: &str = concat!(
        "ff5243480205000000000000f03f0000000000000000f03f9a9999999999e93f000000000000f83f0002000000000000f0",
        "3f9a9999999999e93f00000000000000400004000000000000f03f9a9999999999e93f0000000000000440000600000000",
        "0000f03f9a9999999999e93f00000000000008400200000000000000f03f333333333333e33f0000000000001040666666",
        "666666e63f02000000000000000000000000000020400000000000000000333333333333d33f0000000000000000000000",
        "000000f03f9a9999999999c93f00000000000020400000000000003440000000000000f03fcdccccccccccec3f00000000",
        "00000000333333333333e33f666666666666e63f0200000000000000410000803e000000410000a041cdcc4c3f02000000",
        "000000f03f9a9999999999e93f0000000000000040000000000000e03f0000010000000000002240000000000000f03f00",
        "0200000000000000000000000000002040000000000000f03f000000000000204000000000000034400000000000000000",
        "000000000000e03f030000000000000000000000000000f03f000000000000e03f01000000000000000001000000000000",
        "00000100000000000000000200000000000010400000000000001840000000000000000000001440cdccccccccccec3f00",
        "000000000000f03f0000000000000000",
    );

    fn from_hex(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    /// An earlier hub fed `METER_FEED`, the version 1 chart and a meter tree after it: it decodes
    /// to the chart of the version 1 bytes alone, the tree dropped, and a cut or a longer feed is
    /// still an error.
    #[test]
    fn a_feed_with_a_meter_tree_decodes_as_the_chart_without_it() {
        let v1 = from_hex(V1_CHART);
        let tree = bincode_serde::encode_to_vec(
            chart_analyzer::meter_tree::MeterTimeline::default(),
            config::standard(),
        )
        .unwrap();
        let mut feed = METER_FEED.to_vec();
        feed.extend(&v1);
        feed.extend(&tree);
        let with_tree = Chart::decode(&feed).unwrap();
        let without = Chart::decode(&v1).unwrap();
        assert_eq!(with_tree.beats, without.beats);
        assert_eq!(with_tree.beats_per_bar, without.beats_per_bar);
        assert_eq!(with_tree.curves, without.curves);
        assert_eq!(with_tree.sections.len(), without.sections.len());
        assert_eq!(with_tree.lead.len(), without.lead.len());
        assert!(Chart::decode(&feed[..feed.len() - 1]).is_err(), "cut");
        let mut longer = feed.clone();
        longer.push(0);
        assert!(Chart::decode(&longer).is_err(), "trailing byte");
    }

    #[test]
    fn a_chart_written_before_the_prefix_decodes_with_the_defaults() {
        let bytes = from_hex(V1_CHART);
        assert_ne!(bytes[0], MAGIC[0]);
        let old = Chart::decode(&bytes).unwrap();
        assert_eq!(
            (old.tempo_confidence, old.motion_octave, old.drum_weight),
            (0.0, 0, 1.0)
        );
        // Nor did it have the loudness range or the beat-free curves.
        assert_eq!(old.lra, 0.0);
        let c = &old.curves;
        assert!(c.harmonic_change.is_empty() && c.note_density.is_empty());
        assert!(c.swell.is_empty() && c.drum_weight.is_empty());
        // What the chart held then is still there: it is `chart()` with the defaults.
        let now = chart();
        assert_eq!(old.beats, now.beats);
        assert_eq!(old.curves, now.curves);
        assert_eq!(now.lra, 0.0);
        assert_eq!(old.lead.len(), now.lead.len());
        // It has an anticipation made from its sections, as long as its loudness curve.
        assert_eq!(old.anticipation, synthesized(&old));
        assert_eq!(old.anticipation.len(), old.curves.loudness.len());
        assert_eq!(old.at(1.75), {
            let mut s = now.at(1.75);
            s.tempo_confidence = 0.0;
            s
        });
    }

    #[test]
    fn the_version_2_layout_is_pinned_byte_by_byte() {
        // The frozen `ChartV2` writes the same bytes it reads, and `Chart` reads them as one
        // meter of quarter-note beats.
        let bytes = from_hex(V2_CHART);
        let v2: ChartV2 = decode_whole(&bytes[MAGIC.len() + 1..]).unwrap();
        let mut again = MAGIC.to_vec();
        again.push(2);
        again.extend(bincode_serde::encode_to_vec(&v2, config::standard()).unwrap());
        assert_eq!(again, bytes);
        let back = Chart::decode(&bytes).unwrap();
        assert_eq!(back.at(1.75), chart().at(1.75));
        assert_eq!(back.meter_segments.len(), 1);
        assert_eq!(back.anticipation, synthesized(&back));
        assert_eq!(back.anticipation.len(), back.curves.loudness.len());
        let seg = back.meter_segments[0];
        assert_eq!((seg.beats_per_bar, seg.quarters()), (4, 1.0));
        // Every beat is a quarter note: the beat clock is the beat count, as it was.
        assert_eq!(back.quarter_pos, [0.0, 1.0, 2.0, 3.0, 4.0]);
        // It is the same chart as `chart()` but for the segments the version 3 layout writes.
        assert_eq!(back.encode().unwrap(), chart().encode().unwrap());
    }

    #[test]
    fn a_chart_of_version_6_round_trips_with_its_prefix() {
        let mut json: serde_json::Value = serde_json::from_str(CHART).unwrap();
        json["tempo"]["motion_octave"] = 1.into();
        json["drum_weight"] = 0.25.into();
        let chart = Chart::from_analysis(serde_json::from_value(json).unwrap());
        let bytes = chart.encode().unwrap();
        assert_eq!(&bytes[..5], b"\xFFRCH\x06");
        let back = Chart::decode(&bytes).unwrap();
        assert_eq!(back.encode().unwrap(), bytes);
        let state = back.at(1.75);
        assert_eq!(state.motion_octave, 1);
        assert_eq!(state.drum_weight, 0.25);
        assert_eq!(state.tempo_confidence, 0.9);
    }

    /// `changing()` as the version 3 layout writes it, pinned byte by byte: a bar of 4/4 and then
    /// 7/8. A change to `MeterSeg` (or to a field of `Chart`) changes these bytes and needs a
    /// version bump with a frozen copy of this layout, as `ChartV2` is.
    const V3_CHART: &str = concat!(
        "ff524348030c000000000000f03f0000000000000000f03f9a9999999999e93f00000000000000400002000000000000f03f",
        "9a9999999999e93f00000000000008400004000000000000f03f9a9999999999e93f00000000000010400006000000000000",
        "f03f9a9999999999e93f00000000000014400200000000000000f03f9a9999999999e93f0000000000001640020200000000",
        "0000f03f9a9999999999e93f00000000000018400204000000000000f03f9a9999999999e93f0000000000001a4002060000",
        "00000000f03f9a9999999999e93f0000000000001c400208000000000000f03f9a9999999999e93f0000000000001e40020a",
        "000000000000f03f9a9999999999e93f0000000000002040020c000000000000f03f9a9999999999e93f0000000000002140",
        "0400000000000000f03f9a9999999999e93f0000000000001040666666666666e63f02000000000000000000000000000020",
        "400000000000000000333333333333d33f0000000000000000000000000000f03f9a9999999999c93f000000000000204000",
        "00000000003440000000000000f03fcdccccccccccec3f0000000000000000333333333333e33f666666666666e63f020000",
        "0000000000410000803e000000410000a041cdcc4c3f02000000000000f03f9a9999999999e93f0000000000000040000000",
        "000000e03f0000010000000000002240000000000000f03f000200000000000000000000000000002040000000000000f03f",
        "000000000000204000000000000034400000000000000000000000000000e03f030000000000000000000000000000f03f00",
        "0000000000e03f01000000000000000001000000000000000001000000000000000002000000000000104000000000000018",
        "40000000000000000000001440cdccccccccccec3f00000000000000f03f0000000000000000020000000000000000000000",
        "0000001440040101000000000000e83f00000000000014400000000000003440070102000000000000e83f",
    );

    /// The four beats of a bar of 4/4 and the beats of 7/8 that come after it, with the segments
    /// of the two.
    fn changing() -> Chart {
        let mut chart = chart();
        let beat = |t: f64, bar: i64, pos: i64| Beat {
            t,
            bar,
            pos,
            strength: 1.0,
            confidence: 0.8,
        };
        chart.beats = vec![
            beat(1.0, 0, 0),
            beat(2.0, 0, 1),
            beat(3.0, 0, 2),
            beat(4.0, 0, 3),
            beat(5.0, 1, 0),
            beat(5.5, 1, 1),
            beat(6.0, 1, 2),
            beat(6.5, 1, 3),
            beat(7.0, 1, 4),
            beat(7.5, 1, 5),
            beat(8.0, 1, 6),
            beat(8.5, 2, 0),
        ];
        let seg = |start, end, beats_per_bar, num, den| MeterSeg {
            start,
            end,
            beats_per_bar,
            beat_quarter_num: num,
            beat_quarter_den: den,
            confidence: 0.75,
        };
        chart.meter_segments = vec![seg(0.0, 5.0, 4, 1, 1), seg(5.0, 20.0, 7, 1, 2)];
        chart.finish()
    }

    #[test]
    fn the_version_3_layout_is_pinned_byte_by_byte() {
        // The frozen `ChartV3` writes the same bytes it reads, and `Chart` reads them as the chart
        // it was, with an anticipation made from its sections.
        let bytes = from_hex(V3_CHART);
        let v3: ChartV3 = decode_whole(&bytes[MAGIC.len() + 1..]).unwrap();
        let mut again = MAGIC.to_vec();
        again.push(3);
        again.extend(bincode_serde::encode_to_vec(&v3, config::standard()).unwrap());
        assert!(again == bytes, "the frozen layout of version 3 moved");
        let back = Chart::decode(&bytes).unwrap();
        assert_eq!(back.meter_segments, changing().meter_segments);
        assert_eq!(back.quarter_pos, changing().quarter_pos);
        for t in [0.0, 1.0, 4.9, 5.0, 5.2, 8.5, 9.0] {
            assert_eq!(back.at(t), changing().at(t), "{t}");
        }
        assert_eq!(back.anticipation, synthesized(&back));
        // It is the same chart as `changing()` but for the anticipation the version 4 layout writes.
        assert!(back.encode().unwrap() == changing().encode().unwrap());
    }

    /// The anticipation of a chart's sections as `finish` makes it: the analyzer's one function
    /// over spans of the chart's own sections.
    fn synthesized(chart: &Chart) -> Vec<f64> {
        let spans: Vec<AnticipationSpan> = chart
            .sections
            .iter()
            .map(|s| AnticipationSpan {
                start: s.start,
                energy: s.energy,
                repeat: s.repeat as u32,
                confidence: s.confidence,
            })
            .collect();
        anticipation_spans(
            &spans,
            chart.curves.loudness.len(),
            &chart_analyzer::Params::default(),
        )
    }

    /// `changing()` with an anticipation that is not all 0.
    fn announcing() -> Chart {
        let mut chart = changing();
        chart.anticipation = vec![0.0, 0.25, 0.75];
        chart
    }

    /// `announcing()` as the version 4 layout writes it, pinned byte by byte: the version 3 layout
    /// and the anticipation. A change to `Chart` or to anything it holds changes these bytes and
    /// needs a version bump with a frozen copy of this layout, as `ChartV3` is.
    const V4_CHART: &str = concat!(
        "ff524348040c000000000000f03f0000000000000000f03f9a9999999999e93f00000000000000400002000000000000f03f9a",
        "9999999999e93f00000000000008400004000000000000f03f9a9999999999e93f00000000000010400006000000000000f03f",
        "9a9999999999e93f00000000000014400200000000000000f03f9a9999999999e93f00000000000016400202000000000000f0",
        "3f9a9999999999e93f00000000000018400204000000000000f03f9a9999999999e93f0000000000001a400206000000000000",
        "f03f9a9999999999e93f0000000000001c400208000000000000f03f9a9999999999e93f0000000000001e40020a0000000000",
        "00f03f9a9999999999e93f0000000000002040020c000000000000f03f9a9999999999e93f0000000000002140040000000000",
        "0000f03f9a9999999999e93f0000000000001040666666666666e63f0200000000000000000000000000002040000000000000",
        "0000333333333333d33f0000000000000000000000000000f03f9a9999999999c93f0000000000002040000000000000344000",
        "0000000000f03fcdccccccccccec3f0000000000000000333333333333e33f666666666666e63f020000000000000041000080",
        "3e000000410000a041cdcc4c3f02000000000000f03f9a9999999999e93f0000000000000040000000000000e03f0000010000",
        "000000002240000000000000f03f000200000000000000000000000000002040000000000000f03f0000000000002040000000",
        "00000034400000000000000000000000000000e03f030000000000000000000000000000f03f000000000000e03f0100000000",
        "000000000100000000000000000100000000000000000200000000000010400000000000001840000000000000000000001440",
        "cdccccccccccec3f00000000000000f03f00000000000000000200000000000000000000000000001440040101000000000000",
        "e83f00000000000014400000000000003440070102000000000000e83f030000000000000000000000000000d03f0000000000",
        "00e83f",
    );

    #[test]
    fn the_version_4_layout_is_pinned_byte_by_byte() {
        // The frozen `ChartV4` writes the same bytes it reads, and `Chart` reads them with the
        // loudness fields made from the chart's own curve (no section loudness: 0 LU).
        let chart = announcing();
        let pinned = from_hex(V4_CHART);
        let v4: ChartV4 = decode_whole(&pinned[MAGIC.len() + 1..]).unwrap();
        let mut again = MAGIC.to_vec();
        again.push(4);
        again.extend(bincode_serde::encode_to_vec(&v4, config::standard()).unwrap());
        assert!(again == pinned, "the layout of version 4 moved");
        let back = Chart::decode(&pinned).unwrap();
        assert!(back.encode().unwrap() == chart.encode().unwrap());
        assert_eq!(back.section_loudness_lu, [0.0, 0.0]);
        assert_eq!(back.anticipation, [0.0, 0.25, 0.75]);
        assert_eq!(back.meter_segments, chart.meter_segments);
        for t in [0.0, 0.5, 1.0, 4.9, 5.0, 5.2, 8.5, 9.0] {
            assert_eq!(back.at(t), chart.at(t), "{t}");
        }
        // The curve is read at its frames (a hop of 0.5 s).
        assert_eq!(back.at(0.5).anticipation, 0.25);
        assert_eq!(back.at(1.0).anticipation, 0.75);
        assert_eq!(back.at(0.75).anticipation, 0.5);
    }

    /// `announcing()` as the version 5 layout writes it, pinned byte by byte: the version 4 layout
    /// and the loudness of the sections, the loudness percentile and the silent spans. A change to
    /// `Chart` or to anything it holds changes these bytes and needs a version bump with a frozen
    /// copy of this layout, as `ChartV5` is.
    const V5_CHART: &str = "ff524348050c000000000000f03f0000000000000000f03f9a9999999999e93f00000000000000400002000000000000f03f9a9999999999e93f00000000000008400004000000000000f03f9a9999999999e93f00000000000010400006000000000000f03f9a9999999999e93f00000000000014400200000000000000f03f9a9999999999e93f00000000000016400202000000000000f03f9a9999999999e93f00000000000018400204000000000000f03f9a9999999999e93f0000000000001a400206000000000000f03f9a9999999999e93f0000000000001c400208000000000000f03f9a9999999999e93f0000000000001e40020a000000000000f03f9a9999999999e93f0000000000002040020c000000000000f03f9a9999999999e93f00000000000021400400000000000000f03f9a9999999999e93f0000000000001040666666666666e63f02000000000000000000000000000020400000000000000000333333333333d33f0000000000000000000000000000f03f9a9999999999c93f00000000000020400000000000003440000000000000f03fcdccccccccccec3f0000000000000000333333333333e33f666666666666e63f0200000000000000410000803e000000410000a041cdcc4c3f02000000000000f03f9a9999999999e93f0000000000000040000000000000e03f0000010000000000002240000000000000f03f000200000000000000000000000000002040000000000000f03f000000000000204000000000000034400000000000000000000000000000e03f030000000000000000000000000000f03f000000000000e03f0100000000000000000100000000000000000100000000000000000200000000000010400000000000001840000000000000000000001440cdccccccccccec3f00000000000000f03f00000000000000000200000000000000000000000000001440040101000000000000e83f00000000000014400000000000003440070102000000000000e83f030000000000000000000000000000d03f000000000000e83f02000000000000000000000000000000009a9999999999e13f00";

    #[test]
    fn the_version_5_layout_is_pinned_byte_by_byte() {
        // The frozen `ChartV5` writes the same bytes it reads, and `Chart` reads them as the chart
        // it was, with no kick rolls.
        let chart = announcing();
        let pinned = from_hex(V5_CHART);
        let v5: ChartV5 = decode_whole(&pinned[MAGIC.len() + 1..]).unwrap();
        let mut again = MAGIC.to_vec();
        again.push(5);
        again.extend(bincode_serde::encode_to_vec(&v5, config::standard()).unwrap());
        assert!(again == pinned, "the layout of version 5 moved");
        let back = Chart::decode(&pinned).unwrap();
        assert!(back.kick_rolls.is_empty());
        assert!(back.encode().unwrap() == chart.encode().unwrap());
        assert_eq!(back.section_loudness_lu.len(), back.sections.len());
        assert_eq!(back.at(0.0).silent, chart.at(0.0).silent);
        for t in [0.0, 0.5, 1.0, 4.9, 5.0, 5.2, 8.5, 9.0] {
            assert_eq!(back.at(t), chart.at(t), "{t}");
            assert_eq!(back.at(t).roll, 0.0, "{t}");
        }
        // The silent spans are read as written: a span is silent, its end is not.
        let mut spans = back.clone();
        spans.silent_spans = vec![[0.25, 0.75]];
        let spans = Chart::decode(&spans.encode().unwrap()).unwrap();
        assert!(spans.at(0.5).silent && !spans.at(0.75).silent && !spans.at(0.1).silent);
    }

    /// A kick roll of the 4 x grid kind, as the analyzer writes one.
    fn kick(start: f64, end: f64) -> KickRoll {
        KickRoll {
            start,
            end,
            k: 4,
            bpm: 667.0,
            measured_bpm: 660.0,
            strength: 0.8,
        }
    }

    /// `announcing()` with two kick rolls.
    fn rolling() -> Chart {
        let mut chart = announcing();
        chart.kick_rolls = vec![kick(1.0, 3.0), kick(5.0, 8.0)];
        chart
    }

    /// `rolling()` as the version 6 layout writes it, pinned byte by byte: the version 5 layout and
    /// the kick rolls. A change to `Chart` or to anything it holds changes these bytes and needs a
    /// version bump with a frozen copy of this layout, as `ChartV5` is.
    const V6_CHART: &str = "ff524348060c000000000000f03f0000000000000000f03f9a9999999999e93f00000000000000400002000000000000f03f9a9999999999e93f00000000000008400004000000000000f03f9a9999999999e93f00000000000010400006000000000000f03f9a9999999999e93f00000000000014400200000000000000f03f9a9999999999e93f00000000000016400202000000000000f03f9a9999999999e93f00000000000018400204000000000000f03f9a9999999999e93f0000000000001a400206000000000000f03f9a9999999999e93f0000000000001c400208000000000000f03f9a9999999999e93f0000000000001e40020a000000000000f03f9a9999999999e93f0000000000002040020c000000000000f03f9a9999999999e93f00000000000021400400000000000000f03f9a9999999999e93f0000000000001040666666666666e63f02000000000000000000000000000020400000000000000000333333333333d33f0000000000000000000000000000f03f9a9999999999c93f00000000000020400000000000003440000000000000f03fcdccccccccccec3f0000000000000000333333333333e33f666666666666e63f0200000000000000410000803e000000410000a041cdcc4c3f02000000000000f03f9a9999999999e93f0000000000000040000000000000e03f0000010000000000002240000000000000f03f000200000000000000000000000000002040000000000000f03f000000000000204000000000000034400000000000000000000000000000e03f030000000000000000000000000000f03f000000000000e03f0100000000000000000100000000000000000100000000000000000200000000000010400000000000001840000000000000000000001440cdccccccccccec3f00000000000000f03f00000000000000000200000000000000000000000000001440040101000000000000e83f00000000000014400000000000003440070102000000000000e83f030000000000000000000000000000d03f000000000000e83f02000000000000000000000000000000009a9999999999e13f0002000000000000f03f0000000000000840040000000000d884400000000000a084409a9999999999e93f00000000000014400000000000002040040000000000d884400000000000a084409a9999999999e93f";

    #[test]
    fn the_version_6_layout_is_pinned_byte_by_byte() {
        let chart = rolling();
        let bytes = chart.encode().unwrap();
        let pinned = from_hex(V6_CHART);
        assert!(bytes == pinned, "the layout of version 6 moved");
        let back = Chart::decode(&pinned).unwrap();
        assert!(back.encode().unwrap() == pinned);
        assert_eq!(back.kick_rolls, chart.kick_rolls);
        assert_eq!(back.kick_rolls.len(), 2);
        for t in [0.0, 0.5, 1.0, 2.0, 4.9, 6.5, 9.0] {
            assert_eq!(back.at(t), chart.at(t), "{t}");
        }
        // The two rolls make the whole difference to the version 5 chart.
        let mut plain = chart.clone();
        plain.kick_rolls.clear();
        assert!(plain.encode().unwrap() != bytes);
    }

    #[test]
    fn kick_rolls_that_do_not_fit_are_refused() {
        let with = |edit: &dyn Fn(&mut Vec<KickRoll>)| {
            let mut chart = rolling();
            edit(&mut chart.kick_rolls);
            Chart::decode(&chart.encode().unwrap())
        };
        assert!(with(&|_| {}).is_ok());
        assert!(with(&|r| r.clear()).is_ok());
        // Touching or overlapping rolls are fine, if they are in order of start.
        assert!(with(&|r| r[1].start = 3.0).is_ok());
        assert!(with(&|r| r[1].start = 2.0).is_ok());
        for (what, edit) in [
            (
                "nan start",
                Box::new(|r: &mut Vec<KickRoll>| r[0].start = f64::NAN)
                    as Box<dyn Fn(&mut Vec<KickRoll>)>,
            ),
            ("nan end", Box::new(|r| r[0].end = f64::NAN)),
            ("infinite end", Box::new(|r| r[0].end = f64::INFINITY)),
            ("nan bpm", Box::new(|r| r[1].bpm = f64::NAN)),
            ("nan measured", Box::new(|r| r[1].measured_bpm = f64::NAN)),
            ("nan strength", Box::new(|r| r[1].strength = f64::NAN)),
            ("start at end", Box::new(|r| r[0].start = r[0].end)),
            ("start after end", Box::new(|r| r[0].end = 0.5)),
            ("negative start", Box::new(|r| r[0].start = -1.0)),
            ("k 1", Box::new(|r| r[0].k = 1)),
            ("k 0", Box::new(|r| r[0].k = 0)),
            ("k 5", Box::new(|r| r[1].k = 5)),
            ("bpm 0", Box::new(|r| r[0].bpm = 0.0)),
            ("negative bpm", Box::new(|r| r[0].bpm = -667.0)),
            ("measured 0", Box::new(|r| r[0].measured_bpm = 0.0)),
            ("strength over 1", Box::new(|r| r[0].strength = 1.5)),
            ("negative strength", Box::new(|r| r[0].strength = -0.1)),
            ("unordered", Box::new(|r| r.swap(0, 1))),
        ] {
            assert!(with(&*edit).is_err(), "{what} was accepted");
        }
    }

    #[test]
    fn a_chart_built_from_an_analysis_carries_its_rolls_and_drops_bad_ones() {
        let mut analysis: chart_analyzer::Chart = serde_json::from_str(CHART).unwrap();
        analysis.kick_rolls = vec![kick(1.0, 2.0), kick(4.0, 6.0)];
        let chart = Chart::from_analysis(analysis.clone());
        assert_eq!(chart.kick_rolls, analysis.kick_rolls);
        assert!(chart.at(5.0).roll > 0.99);
        analysis.kick_rolls[1].k = 7;
        assert!(Chart::from_analysis(analysis).kick_rolls.is_empty());
    }

    /// 120 s at 120 bpm with the rolls of a song that has 16th-note kick runs.
    fn rolled_song() -> Chart {
        use crate::scene::fixtures;
        let mut chart = fixtures::chart(&[(0.0, 60.0, 0.4), (60.0, 120.0, 0.8)]);
        chart.kick_rolls = vec![kick(37.2, 46.7), kick(106.2, 111.2)];
        chart
    }

    #[test]
    fn roll_is_0_without_rolls_1_well_inside_and_0_well_outside() {
        let mut chart = rolled_song();
        assert_eq!(chart.at(10.0).roll, 0.0);
        assert_eq!(chart.at(37.0).roll, 0.0);
        assert_eq!(chart.at(37.2).roll, 0.0);
        assert_eq!(chart.at(42.0).roll, 1.0);
        assert_eq!(chart.at(46.7).roll, 0.0);
        assert_eq!(chart.at(50.0).roll, 0.0);
        assert_eq!(chart.at(108.0).roll, 1.0);
        chart.kick_rolls.clear();
        for i in 0..2400 {
            assert_eq!(chart.at(f64::from(i) * 0.05).roll, 0.0);
        }
        assert_eq!(ChartState::default().roll, 0.0);
    }

    #[test]
    fn the_ramps_of_a_roll_are_smoothsteps_of_equal_length_at_both_ends() {
        let chart = rolled_song();
        let (start, end) = (37.2, 46.7);
        for d in [0.0, 0.05, 0.1, 0.25, 0.4, 0.5] {
            let up = chart.at(start + d).roll;
            let down = chart.at(end - d).roll;
            assert!((up - down).abs() < 1e-12, "{d}: {up} against {down}");
            let x = d / ROLL_RAMP;
            assert!((up - x * x * (3.0 - 2.0 * x)).abs() < 1e-12, "{d}");
        }
        assert!((chart.at(start + 0.25).roll - 0.5).abs() < 1e-12);
        // Monotone up over the ramp, and 1 from its end.
        let mut last = 0.0;
        for i in 0..=100 {
            let roll = chart.at(start + f64::from(i) * 0.005).roll;
            assert!(roll >= last);
            last = roll;
        }
        assert_eq!(last, 1.0);
    }

    #[test]
    fn a_roll_shorter_than_two_ramps_peaks_under_1_and_overlapping_rolls_take_the_highest() {
        let mut chart = rolled_song();
        chart.kick_rolls = vec![kick(10.0, 10.5)];
        let peak = chart.at(10.25).roll;
        assert!((peak - 0.5 * 0.5).abs() < 1e-12, "{peak}");
        chart.kick_rolls = vec![kick(10.0, 14.0), kick(12.0, 12.2), kick(13.0, 20.0)];
        let solo = |i: usize, t: f64| {
            let mut one = chart.clone();
            one.kick_rolls = vec![chart.kick_rolls[i].clone()];
            one.at(t).roll
        };
        for t in [10.1, 12.1, 13.2, 13.8, 14.2, 19.9] {
            let want = (0..3).map(|i| solo(i, t)).fold(0.0, f64::max);
            assert_eq!(chart.at(t).roll, want, "{t}");
        }
        // Where the first one is falling, the second one rising lifts it.
        assert!(chart.at(13.75).roll > solo(0, 13.75));
        assert_eq!(chart.at(13.5).roll, 1.0);
    }

    #[test]
    fn a_kick_roll_never_drives_more_than_three_flashes_a_second() {
        let chart = rolled_song();
        let mut plain = chart.clone();
        plain.kick_rolls.clear();
        const HZ: f64 = 240.0;
        let samples = (120.0 * HZ) as usize;
        let mut crossings = vec![];
        let mut above = false;
        let (mut rise_from, mut rise_took) = (None, vec![]);
        let mut before = 0.0;
        for i in 0..samples {
            let t = i as f64 / HZ;
            let (with, without) = (chart.at(t), plain.at(t));
            // The roll leaks into nothing else: every other field is the one of the song with
            // no rolls (the beat clock, the pulse, the events, the loudness, the accents).
            let mut same = with.clone();
            same.roll = 0.0;
            assert_eq!(same, without, "{t}");
            let roll = with.roll;
            assert!((0.0..=1.0).contains(&roll), "{t}: {roll}");
            if (roll > 0.5) != above {
                above = roll > 0.5;
                crossings.push(t);
            }
            // The time from the first sample over 0 to the first at 1.
            if before == 0.0 && roll > 0.0 {
                rise_from = Some(t);
            }
            if let (Some(from), true) = (rise_from, roll >= 1.0) {
                rise_took.push(t - from);
                rise_from = None;
            }
            if roll == 0.0 {
                rise_from = None;
            }
            before = roll;
        }
        // Four crossings in all (up and down at each of the two rolls), none within a second of
        // another: at most one every 9 s here, and never 3 in any second.
        assert_eq!(crossings.len(), 4, "{crossings:?}");
        for &t in &crossings {
            let in_a_second = crossings.iter().filter(|&&c| c >= t && c < t + 1.0).count();
            assert!(in_a_second <= 3, "{in_a_second} crossings from {t}");
        }
        assert_eq!(rise_took.len(), 2, "{rise_took:?}");
        assert!(rise_took.iter().all(|&took| took >= 0.33), "{rise_took:?}");
        // The fastest change in one sample is far under what would read as a flash.
        let mut fastest: f64 = 0.0;
        for i in 1..samples {
            let (a, b) = (
                chart.at((i - 1) as f64 / HZ).roll,
                chart.at(i as f64 / HZ).roll,
            );
            fastest = fastest.max((b - a).abs() * HZ);
        }
        assert!(fastest <= 1.5 / ROLL_RAMP + 1e-9, "{fastest} a second");
    }

    #[test]
    fn the_loudness_of_a_chart_that_does_not_fit_is_refused() {
        let with = |edit: &dyn Fn(&mut Chart)| {
            let mut chart = announcing();
            edit(&mut chart);
            Chart::decode(&chart.encode().unwrap())
        };
        assert!(with(&|_| {}).is_ok());
        assert!(with(&|c| c.section_loudness_lu.pop().map(drop).unwrap_or(())).is_err());
        assert!(with(&|c| c.section_loudness_lu[0] = -1.0).is_err());
        assert!(with(&|c| c.section_loudness_lu[0] = f64::NAN).is_err());
        assert!(with(&|c| c.loudness_p10 = 1.5).is_err());
        assert!(with(&|c| c.silent_spans = vec![[2.0, 1.0]]).is_err());
        assert!(with(&|c| c.silent_spans = vec![[0.0, 1.0], [0.5, 2.0]]).is_err());
        assert!(with(&|c| c.silent_spans = vec![[0.0, 1.0], [1.0, 2.0]]).is_ok());
    }

    #[test]
    fn a_decoder_of_version_4_refuses_a_version_5_chart() {
        let v5 = from_hex(V5_CHART);
        let body = v5.strip_prefix(&MAGIC).unwrap();
        let (&version, body) = body.split_first().unwrap();
        assert_eq!(version, 5);
        // The layout of version 4 does not read what is left over (a chart of 5 has more).
        assert!(decode_whole::<ChartV4>(body).is_err());
        assert!(Chart::decode(&from_hex(V4_CHART)).is_ok());
        assert!(Chart::decode(&v5).is_ok());
    }

    #[test]
    fn a_decoder_of_version_5_refuses_a_version_6_chart() {
        for chart in [announcing(), rolling()] {
            let v6 = chart.encode().unwrap();
            let body = v6.strip_prefix(&MAGIC).unwrap();
            let (&version, body) = body.split_first().unwrap();
            assert_eq!(version, 6);
            // The layout of version 5 does not read what is left over (a chart of 6 has more,
            // if only the length of its rolls).
            assert!(decode_whole::<ChartV5>(body).is_err());
            assert!(Chart::decode(&v6).is_ok());
        }
        assert!(Chart::decode(&from_hex(V5_CHART)).is_ok());
    }

    #[test]
    fn an_anticipation_out_of_range_or_of_the_wrong_length_is_refused() {
        let with = |anticipation: Vec<f64>| {
            let mut chart = announcing();
            chart.anticipation = anticipation;
            Chart::decode(&chart.encode().unwrap())
        };
        assert!(with(vec![0.0, 0.5, 1.0]).is_ok());
        for (what, bad) in [
            ("nan", vec![0.0, f64::NAN, 0.5]),
            ("negative", vec![0.0, -0.01, 0.5]),
            ("over one", vec![0.0, 1.01, 0.5]),
            ("infinite", vec![0.0, f64::INFINITY, 0.5]),
            ("one short", vec![0.0, 0.5]),
            ("one long", vec![0.0, 0.1, 0.2, 0.3]),
        ] {
            assert!(with(bad).is_err(), "{what} was accepted");
        }
        // None is accepted, and made from the sections.
        let none = with(vec![]).unwrap();
        assert_eq!(none.anticipation, synthesized(&none));
        assert_eq!(none.anticipation.len(), 3);
    }

    #[test]
    fn an_anticipation_with_fewer_than_two_sections_is_refused_and_reads_as_0() {
        let mut one = announcing();
        one.sections.truncate(1);
        one.section_loudness_lu.truncate(1);
        assert!(one.anticipation.iter().any(|&v| v != 0.0));
        assert!(Chart::decode(&one.encode().unwrap()).is_err());
        // A chart built in code with it reads 0 all the same.
        for t in [0.0, 0.5, 1.0] {
            assert_eq!(one.at(t).anticipation, 0.0);
        }
        let mut none = announcing();
        none.sections.clear();
        none.section_loudness_lu.clear();
        assert!(Chart::decode(&none.encode().unwrap()).is_err());
        // All 0 is fine with one section.
        one.anticipation = vec![0.0; 3];
        assert!(Chart::decode(&one.encode().unwrap()).is_ok());
    }

    /// The decoder of version 3: the arms `a86fe6351` had. A chart of version 4 is not one of
    /// them, which is what an old controller does with a chart from a new hub.
    fn decode_as_version_3(bytes: &[u8]) -> anyhow::Result<()> {
        let body = bytes.strip_prefix(&MAGIC).unwrap();
        let (&version, body) = body.split_first().unwrap();
        match version {
            3 => decode_whole::<ChartV3>(body).map(drop),
            2 => decode_whole::<ChartV2>(body).map(drop),
            _ => anyhow::bail!("chart has unknown version {version}"),
        }
    }

    /// The strength of an onset event is the stream's own, cut to 0 to 1 as a beat's is: the
    /// analyzer never gives a stream event less than its `pick_floor` (0.2), so the 0.05 that
    /// `events_in` used to cut at never bound. This holds for a chart made now and for every
    /// version a decoder still reads (the pinned V1 to V5 charts), whose stored events a floor of
    /// 0.05 would have changed if one were below it.
    #[test]
    fn onset_event_strengths_are_the_streams_own_and_at_least_the_pick_floor() {
        use std::f32::consts::PI;
        let floor = f64::from(chart_analyzer::Params::default().pick_floor);
        assert!(floor >= 0.05);
        let from_audio = {
            // 16 s of a low thump every half second and a noise tick every quarter.
            let sr = 22_050usize;
            let mut x = vec![0.0f32; 16 * sr];
            for k in 0..32 {
                let at = k * sr / 2;
                for j in 0..sr / 10 {
                    let t = j as f32 / sr as f32;
                    x[at + j] += 0.9 * (-t * 30.0).exp() * (2.0 * PI * 60.0 * t).sin();
                }
            }
            let mut state = 12345u32;
            for k in 0..64 {
                let at = k * sr / 4;
                for j in 0..sr / 50 {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    x[at + j] += 0.3 * ((state >> 16) as f32 / 32768.0 - 1.0);
                }
            }
            Chart::from_analysis(
                chart_analyzer::analyze_with(&x, &chart_analyzer::Params::default()).unwrap(),
            )
        };
        let mut charts = vec![from_audio];
        for hex in [V1_CHART, V2_CHART, V3_CHART, V4_CHART, V5_CHART] {
            charts.push(Chart::decode(&from_hex(hex)).unwrap());
        }
        let mut seen = 0;
        for chart in &charts {
            let mut events = vec![];
            chart.events_in(0.0, 1e9, &mut events);
            for (index, kind) in [
                (0, ChartEventKind::Low),
                (1, ChartEventKind::Mid),
                (2, ChartEventKind::High),
            ] {
                let stream = &chart.streams[index];
                assert!(
                    stream.iter().all(|&(_, s)| s >= floor),
                    "stream {index} has an event under the pick floor: {stream:?}"
                );
                let told: Vec<f32> = events
                    .iter()
                    .filter(|e| e.kind == kind)
                    .map(|e| e.strength)
                    .collect();
                let own: Vec<f32> = stream
                    .iter()
                    .map(|&(_, s)| s.clamp(0.0, 1.0) as f32)
                    .collect();
                assert_eq!(told, own, "stream {index}");
                seen += own.len();
            }
        }
        assert!(seen > 0, "the charts have onset events");
        // Nothing but 0 to 1 is cut: a weak event of an odd chart is told as it is.
        let mut odd = charts.remove(1);
        odd.streams[0] = vec![(1.0, 0.01), (2.0, 1.5)];
        let mut events = vec![];
        odd.events_in(0.0, 5.0, &mut events);
        let low: Vec<f32> = events
            .iter()
            .filter(|e| e.kind == ChartEventKind::Low)
            .map(|e| e.strength)
            .collect();
        assert_eq!(low, [0.01, 1.0]);
    }

    #[test]
    fn city_craft_reads_the_same_events_from_a_v3_and_a_v4_chart() {
        // City Craft reads `events_in` and the state's grid and levels, none of which version 4
        // moves: the same song over either wire gives the same.
        let v3 = Chart::decode(&from_hex(V3_CHART)).unwrap();
        let v4 = Chart::decode(&v3.encode().unwrap()).unwrap();
        let (mut a, mut b) = (vec![], vec![]);
        for (from, to) in [(0.0, 25.0), (4.0, 6.0), (-1.0, 0.5)] {
            v3.events_in(from, to, &mut a);
            v4.events_in(from, to, &mut b);
            assert!(!a.is_empty());
            assert_eq!(a, b, "{from} {to}");
        }
        for t in [0.0, 1.0, 5.2, 8.5, 19.0] {
            assert_eq!(v3.at(t), v4.at(t), "{t}");
        }
    }

    #[test]
    fn a_drumless_chart_stays_drumless_over_the_version_4_wire_and_keeps_its_grid() {
        let chart = crate::test_songs::drumless_chart();
        let back = Chart::decode(&chart.encode().unwrap()).unwrap();
        assert!(back.drumless());
        assert!(back.at(10.0).drum_local.is_some_and(|w| w < DRUMLESS_BELOW));
        let mut events = vec![];
        back.events_in(0.0, 20.0, &mut events);
        assert!(events.iter().any(|e| e.kind == ChartEventKind::Beat));
        assert!(!events.iter().any(|e| e.kind == ChartEventKind::Low));
    }

    #[test]
    fn a_decoder_of_version_3_refuses_a_version_4_chart() {
        let v4 = announcing().encode().unwrap();
        assert!(decode_as_version_3(&v4).is_err());
        // The same decoder takes the version 3 chart, and ours takes both.
        assert!(decode_as_version_3(&from_hex(V3_CHART)).is_ok());
        assert!(Chart::decode(&from_hex(V3_CHART)).is_ok());
        assert!(Chart::decode(&v4).is_ok());
    }

    #[test]
    fn a_song_of_fewer_than_two_sections_has_no_anticipation() {
        let mut one = chart();
        one.sections.truncate(1);
        let one = one.finish();
        assert_eq!(one.anticipation.len(), one.curves.loudness.len());
        assert!(one.anticipation.iter().all(|&v| v == 0.0));
        let mut none = chart();
        none.sections.clear();
        let none = none.finish();
        assert!(none.anticipation.iter().all(|&v| v == 0.0));
        for t in [0.0, 0.5, 1.0, 7.9, 19.0] {
            assert_eq!(one.at(t).anticipation, 0.0);
            assert_eq!(none.at(t).anticipation, 0.0);
        }
        // A chart with no loudness curve has no anticipation to be as long as.
        let mut bare = chart();
        bare.curves = CurvesWire::default();
        bare.anticipation.clear();
        let bare = bare.finish();
        assert!(bare.anticipation.is_empty());
        assert_eq!(bare.at(3.0).anticipation, 0.0);
    }

    #[test]
    fn the_drum_weight_here_is_the_curve_else_the_songs() {
        // A chart of version 1 has no curve and the song's weight of 1.
        let v1 = Chart::decode(&from_hex(V1_CHART)).unwrap();
        assert_eq!(v1.drum_at(3.0), 1.0);
        assert_eq!(v1.at(3.0).drum_local, Some(1.0));
        // A chart with a curve reads it, between its frames as `curve` does.
        let mut chart = changing();
        chart.curves.drum_weight = vec![0.0, 1.0, 0.5];
        assert_eq!(chart.drum_at(0.0), 0.0);
        assert_eq!(chart.drum_at(0.25), 0.5);
        assert_eq!(chart.drum_at(0.5), 1.0);
        assert_eq!(chart.at(0.5).drum_local, Some(1.0));
        // Without a curve, the song's weight, kept to 0 to 1.
        chart.curves.drum_weight.clear();
        chart.drum_weight = 0.25;
        assert_eq!(chart.drum_at(7.0), 0.25);
        chart.drum_weight = 1.5;
        assert_eq!(chart.drum_at(7.0), 1.0);
        // A state `Chart::at` did not make has none.
        assert_eq!(ChartState::default().drum_local, None);
    }

    #[test]
    fn the_state_carries_the_loudness_range() {
        let mut chart = changing();
        chart.lra = 7.5;
        assert_eq!(chart.at(2.0).lra, 7.5);
        assert_eq!(Chart::decode(&from_hex(V1_CHART)).unwrap().at(2.0).lra, 0.0);
    }

    /// A 30 s analysis bundle whose structure is three sections that come in hard, with the
    /// anticipation the analysis makes of them.
    fn bundle_of_a_song() -> chart_analyzer::AnalysisBundle {
        let samples: Vec<f32> = (0..22_050 * 30)
            .map(|i| (i as f32 * 0.05).sin() * 0.3)
            .collect();
        let mut bundle = chart_analyzer::analyze_bundle(&samples);
        let d = bundle.duration;
        let section = |start, end, energy, repeat, confidence| chart_analyzer::chart::Section {
            start,
            end,
            label: "A".into(),
            energy,
            repeat,
            confidence,
        };
        bundle.structure.sections = vec![
            section(0.0, d / 3.0, 0.3, 0, 0.9),
            section(d / 3.0, 2.0 * d / 3.0, 0.9, 0, 0.8),
            section(2.0 * d / 3.0, d, 0.4, 1, 0.7),
        ];
        bundle.structure.section_loudness_lu = vec![12.0, 36.0, 16.0];
        bundle.structure.section_stats = vec![
            chart_analyzer::bundle::SectionStats {
                avg_drum_weight: 0.0,
                avg_feel: 0.0,
                avg_note_density: 0.0,
                avg_brightness: 0.0,
                avg_loudness: 0.0,
            };
            3
        ];
        let nc = bundle.curves.loudness.len();
        bundle.curves.anticipation = chart_analyzer::bundle::anticipation(
            &bundle.structure.sections,
            nc,
            &chart_analyzer::Params::default(),
        );
        bundle.validate().unwrap();
        bundle
    }

    #[test]
    fn from_bundle_and_from_analysis_agree_on_every_lookup_with_the_meter_search_off() {
        let bundle = bundle_of_a_song();
        let from_bundle = Chart::from_bundle(&bundle);
        let from_analysis = Chart::from_analysis(bundle.to_chart());
        assert!(from_bundle.anticipation.iter().any(|&v| v > 0.0));
        assert!(
            from_bundle
                .anticipation
                .iter()
                .zip(&from_analysis.anticipation)
                .all(|(a, b)| a.to_bits() == b.to_bits())
                && from_bundle.anticipation.len() == from_analysis.anticipation.len()
        );
        let mut t = -1.0;
        while t < bundle.duration + 2.0 {
            assert_eq!(from_bundle.at(t), from_analysis.at(t), "{t}");
            t += 0.173;
        }
        // The one segment of the bundle ends with the song, the one of `from_analysis` with the
        // last of the beats and sections: that may differ, and no lookup does.
        assert_eq!(from_bundle.meter_segments.len(), 1);
    }

    #[test]
    fn from_bundle_carries_the_bundles_anticipation_to_the_bit() {
        let mut bundle = bundle_of_a_song();
        let nc = bundle.curves.loudness.len();
        // A curve of the bundle's own that the sections do not make.
        bundle.curves.anticipation = (0..nc).map(|i| (i % 7) as f64 / 8.0).collect();
        bundle.validate().unwrap();
        let chart = Chart::from_bundle(&bundle);
        assert!(
            chart.anticipation.len() == nc
                && chart
                    .anticipation
                    .iter()
                    .zip(&bundle.curves.anticipation)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        assert_ne!(chart.anticipation, synthesized(&chart));
        assert_eq!(
            chart.at(0.3).anticipation,
            curve(&chart.anticipation, chart.curves.hop, 0.3)
        );
        // The default analysis makes the same curve as the one the version 3 reader makes.
        let analysis = bundle_of_a_song();
        assert_eq!(
            Chart::from_analysis(analysis.to_chart()).anticipation,
            analysis.curves.anticipation
        );
    }

    #[test]
    fn an_invalid_bundle_falls_back_to_the_synthesized_anticipation() {
        let mut bundle = bundle_of_a_song();
        bundle.curves.anticipation[3] = 2.0;
        assert!(bundle.validate().is_err());
        let chart = Chart::from_bundle(&bundle);
        assert_eq!(chart.anticipation, synthesized(&chart));
        // So does a curve of the wrong length.
        let mut bundle = bundle_of_a_song();
        bundle.curves.anticipation.pop();
        let chart = Chart::from_bundle(&bundle);
        assert_eq!(chart.anticipation, synthesized(&chart));
        assert_eq!(chart.anticipation.len(), chart.curves.loudness.len());
    }

    #[test]
    fn chart_from_bundle_with_fewer_than_two_sections() {
        for keep in [0usize, 1] {
            let mut bundle = bundle_of_a_song();
            bundle.structure.sections.truncate(keep);
            bundle.structure.section_loudness_lu.truncate(keep);
            bundle.structure.section_stats.truncate(keep);
            let nc = bundle.curves.loudness.len();
            // A curve of the bundle's own that is not 0, as a bundle of one section may carry.
            bundle.curves.anticipation = (0..nc).map(|i| (i % 7) as f64 / 8.0).collect();
            let chart = Chart::from_bundle(&bundle);
            assert_eq!(chart.sections.len(), keep);
            // The bundle's curve is not taken: the chart's own is the one made from its sections.
            assert_eq!(chart.anticipation, synthesized(&chart));
            assert!(chart.anticipation.iter().all(|&v| v == 0.0));
            assert_eq!(chart.anticipation.len(), nc);
            for t in [0.0, 0.5, 3.0, 29.0] {
                assert_eq!(chart.at(t).anticipation, 0.0);
            }
            // It is a chart that the decoder accepts.
            assert!(Chart::decode(&chart.encode().unwrap()).is_ok());
        }
        // Two sections are enough to take the bundle's curve.
        let mut bundle = bundle_of_a_song();
        bundle.structure.sections.truncate(2);
        bundle.structure.section_loudness_lu.truncate(2);
        bundle.structure.section_stats.truncate(2);
        let nc = bundle.curves.loudness.len();
        bundle.curves.anticipation = (0..nc).map(|i| (i % 7) as f64 / 8.0).collect();
        let chart = Chart::from_bundle(&bundle);
        assert_eq!(chart.anticipation, bundle.curves.anticipation);
    }

    #[test]
    fn a_chart_of_version_3_holds_its_tempo_and_bar_across_a_change_of_meter() {
        let chart = changing();
        // 1 quarter a second all through, a beat of 1 quarter in 4/4 and of half a quarter in
        // 7/8: the quarter notes before each beat.
        assert_eq!(
            chart.quarter_pos,
            [0.0, 1.0, 2.0, 3.0, 4.0, 4.5, 5.0, 5.5, 6.0, 6.5, 7.0, 7.5]
        );
        // The quarter clock is continuous across the cut and the bar is a whole one at it.
        let (before, at, after) = (chart.at(4.999), chart.at(5.0), chart.at(5.001));
        assert!(before.beat < at.beat && at.beat < after.beat);
        assert!((at.beat - 4.0).abs() < 1e-9);
        assert!((after.beat - before.beat) < 0.01);
        assert_eq!(
            (before.beats_per_bar, at.beats_per_bar, after.beats_per_bar),
            (4.0, 7.0, 7.0)
        );
        assert!((at.bar - 1.0).abs() < 1e-9);
        assert!(before.bar < at.bar && (1.0 - before.bar) < 0.01);
        // The tempo is 60 quarter notes a minute before, across and after the cut, though the
        // beats are a second apart in 4/4 and half a second in 7/8.
        for t in [2.5, 4.5, 5.0, 5.2, 7.2] {
            assert!((chart.at(t).bpm - 60.0).abs() < 1e-9, "{t}");
        }
        // The beat of a bar is read from the segment the beat is in, however far into it.
        for t in [0.5, 4.99, 5.0, 8.4, 8.5, 8.6, 12.0] {
            let s = chart.at(t);
            let beat_in_bar = (s.bar.max(0.0).fract() * s.beats_per_bar) as u32 + 1;
            assert!((1..=s.beats_per_bar as u32).contains(&beat_in_bar), "{t}");
        }
    }

    #[test]
    fn a_chart_with_no_beats_has_the_meter_of_the_segment_at_hand() {
        let mut chart = changing();
        chart.beats.clear();
        let chart = chart.finish();
        assert!(chart.quarter_pos.is_empty());
        assert_eq!(chart.at(1.0).beats_per_bar, 4.0);
        assert_eq!(chart.at(6.0).beats_per_bar, 7.0);
        let state = chart.at(6.0);
        assert_eq!((state.bpm, state.beat, state.bar), (0.0, 0.0, 0.0));
    }

    #[test]
    fn meter_segments_that_cannot_be_used_are_refused() {
        let good = changing();
        let refuse = |name: &str, edit: &dyn Fn(&mut Vec<MeterSeg>)| {
            let mut bad = good.clone();
            edit(&mut bad.meter_segments);
            assert!(Chart::decode(&bad.encode().unwrap()).is_err(), "{name}");
        };
        refuse("none", &|s| s.clear());
        refuse("a beat of no length (den)", &|s| s[1].beat_quarter_den = 0);
        refuse("a beat of no length (num)", &|s| s[1].beat_quarter_num = 0);
        refuse("no beats to a bar", &|s| s[0].beats_per_bar = 0);
        refuse("one beat to a bar", &|s| s[0].beats_per_bar = 1);
        refuse("eight beats to a bar", &|s| s[1].beats_per_bar = 8);
        refuse("a start that is not a number", &|s| s[0].start = f64::NAN);
        refuse("an end that is not finite", &|s| s[1].end = f64::INFINITY);
        refuse("a confidence that is not a number", &|s| {
            s[1].confidence = f64::NAN
        });
        refuse("a confidence over 1", &|s| s[1].confidence = 1.5);
        refuse("an end before the start", &|s| s[1].end = 4.0);
        refuse("a gap", &|s| s[1].start = 6.0);
        refuse("an overlap", &|s| s[1].start = 4.0);
        refuse("out of order", &|s| s.swap(0, 1));
        refuse("the same start twice", &|s| {
            s[0].end = 0.0;
            s[1].start = 0.0;
        });
        // Truncated and over-long payloads are errors, not panics.
        let bytes = good.encode().unwrap();
        for n in 0..bytes.len() {
            let _ = Chart::decode(&bytes[..n]);
        }
        let mut long = bytes;
        long.push(0);
        assert!(Chart::decode(&long).is_err());
        // The good one decodes.
        assert!(Chart::decode(&good.encode().unwrap()).is_ok());
    }

    #[test]
    fn what_does_not_fit_the_meter_segments_is_refused() {
        let good = changing();
        let refuse = |name: &str, edit: &dyn Fn(&mut Chart)| {
            let mut bad = good.clone();
            edit(&mut bad);
            assert!(Chart::decode(&bad.encode().unwrap()).is_err(), "{name}");
        };
        refuse("a first segment that starts late", &|c| {
            c.meter_segments[0].start = 0.5;
        });
        refuse("one segment, [1, 2]", &|c| {
            c.meter_segments = vec![MeterSeg {
                start: 1.0,
                end: 2.0,
                ..c.meter_segments[0]
            }];
        });
        refuse("a segment of no length at the end", &|c| {
            let end = c.meter_segments[1].end;
            c.meter_segments.push(MeterSeg {
                start: end,
                end,
                ..c.meter_segments[1]
            });
        });
        refuse("a cut that is no beat", &|c| {
            c.meter_segments[0].end = 5.25;
            c.meter_segments[1].start = 5.25;
        });
        refuse("a cut on a beat that is no downbeat", &|c| {
            c.meter_segments[0].end = 5.5;
            c.meter_segments[1].start = 5.5;
        });
        refuse("a beat that is not a number", &|c| c.beats[3].t = f64::NAN);
        refuse("beats out of order", &|c| c.beats[3].t = 0.5);
        refuse("a beat after the song", &|c| c.beats[11].t = 25.0);
        refuse("a beat before the song", &|c| c.beats[0].t = -1.0);
        refuse("a position past the bar", &|c| c.beats[1].pos = 4);
        refuse("a negative position", &|c| c.beats[1].pos = -1);
        refuse("a section after the song", &|c| c.sections[1].end = 25.0);
        refuse("a section that is not a number", &|c| {
            c.sections[0].start = f64::NAN;
        });
        refuse("beats per bar that is not a number", &|c| {
            c.beats_per_bar = f64::NAN;
        });
        // The same, in the layout of version 2, which has no segments of its own to check but
        // the beats per bar: a division by a number that is not one is refused.
        let v2_with = |edit: &dyn Fn(&mut ChartV2)| {
            let mut v2: ChartV2 = decode_whole(&from_hex(V2_CHART)[MAGIC.len() + 1..]).unwrap();
            edit(&mut v2);
            let mut bytes = MAGIC.to_vec();
            bytes.push(2);
            bytes.extend(bincode_serde::encode_to_vec(&v2, config::standard()).unwrap());
            Chart::decode(&bytes)
        };
        assert!(v2_with(&|_| {}).is_ok());
        for beats_per_bar in [f64::NAN, f64::INFINITY, 0.0, 1.0, 8.0, 3.5, -4.0] {
            assert!(
                v2_with(&|v2| v2.beats_per_bar = beats_per_bar).is_err(),
                "{beats_per_bar} beats to the bar"
            );
        }
        assert!(v2_with(&|v2| v2.beats[0].t = f64::NAN).is_err());
        assert!(v2_with(&|v2| v2.beats[2].t = 0.1).is_err());
        assert!(v2_with(&|v2| v2.beats[1].pos = 4).is_err());
        assert!(v2_with(&|v2| v2.sections[1].end = f64::NAN).is_err());
        // The same of a chart of version 1, whose layout is read only: its bytes with the first
        // beat's time (the 8 bytes after the count) a number that is not one.
        let mut v1 = from_hex(V1_CHART);
        assert!(Chart::decode(&v1).is_ok());
        v1[1..9].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(Chart::decode(&v1).is_err());
        // A song with nothing in it has a segment of no length, and is whole.
        let empty = Chart::from_analysis(chart_analyzer::Chart::empty(0.0));
        assert!(Chart::decode(&empty.encode().unwrap()).is_ok());
        // A song with one beat at 0 and no sections is whole too.
        let mut one = chart();
        one.beats.truncate(1);
        one.sections.clear();
        one.section_loudness_lu.clear();
        one.meter_segments.clear();
        let one = one.finish();
        assert!(Chart::decode(&one.encode().unwrap()).is_ok());
    }

    #[test]
    fn sections_out_of_order_or_overlapping_and_a_bad_song_section_are_refused() {
        assert!(decoded_with(|_| {}).is_ok());
        let section = |c: &Chart, start: f64, end: f64| Section {
            start,
            end,
            ..c.sections[0].clone()
        };
        let cases: Vec<(&str, Box<dyn FnOnce(&mut Chart)>)> = vec![
            (
                "before the one before",
                Box::new(|c| {
                    let (a, b) = (section(c, 4.0, 5.0), section(c, 1.0, 2.0));
                    c.sections = vec![a, b];
                    c.section_loudness_lu = vec![0.0; 2];
                }),
            ),
            (
                "overlapping",
                Box::new(|c| {
                    let (a, b) = (section(c, 0.0, 5.0), section(c, 4.0, 6.0));
                    c.sections = vec![a, b];
                    c.section_loudness_lu = vec![0.0; 2];
                }),
            ),
            (
                "song start after end",
                Box::new(|c| {
                    c.song = Arc::from(vec![SongSection {
                        start: 3.0,
                        end: 1.0,
                        level: 0.5,
                    }])
                }),
            ),
            (
                "song before 0",
                Box::new(|c| {
                    c.song = Arc::from(vec![SongSection {
                        start: -1.0,
                        end: 1.0,
                        level: 0.5,
                    }])
                }),
            ),
            (
                "song level",
                Box::new(|c| {
                    c.song = Arc::from(vec![SongSection {
                        start: 0.0,
                        end: 1.0,
                        level: f32::NAN,
                    }])
                }),
            ),
            (
                "song end",
                Box::new(|c| {
                    c.song = Arc::from(vec![SongSection {
                        start: 0.0,
                        end: f32::INFINITY,
                        level: 0.5,
                    }])
                }),
            ),
        ];
        for (name, change) in cases {
            assert!(decoded_with(change).is_err(), "{name}");
        }
    }

    /// Many sections over a long curve: a chart that is in order decodes at once (each section
    /// reads its own frames), and one whose sections all cover the whole song is refused before
    /// any work is made from them, in every layout that has sections.
    #[test]
    fn many_sections_over_many_frames_decode_at_once_or_are_refused_at_once() {
        const SECTIONS: usize = 20_000;
        const FRAMES: usize = 400_000;
        let mut big = chart();
        let end = big.meter_segments.last().unwrap().end;
        big.curves.hop = end / FRAMES as f64;
        big.curves.feel = vec![1.0; FRAMES];
        big.curves.drum_weight = vec![0.5; FRAMES];
        let template = big.sections[0].clone();
        let width = end / SECTIONS as f64;
        let sections = |overlap: bool| -> Vec<Section> {
            (0..SECTIONS)
                .map(|i| Section {
                    start: if overlap { 0.0 } else { i as f64 * width },
                    end: if overlap { end } else { (i + 1) as f64 * width },
                    ..template.clone()
                })
                .collect()
        };
        big.sections = sections(false);
        big.section_loudness_lu = vec![0.0; SECTIONS];
        big.anticipation.clear();
        let started = std::time::Instant::now();
        let decoded = Chart::decode(&big.encode().unwrap()).unwrap();
        assert_eq!(decoded.sections.len(), SECTIONS);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );

        big.sections = sections(true);
        let started = std::time::Instant::now();
        assert!(Chart::decode(&big.encode().unwrap()).is_err());
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );

        // The layouts that make their meter segments after reading are refused before that.
        let mut v2: ChartV2 = decode_whole(&from_hex(V2_CHART)[MAGIC.len() + 1..]).unwrap();
        v2.curves.hop = end / FRAMES as f64;
        v2.curves.feel = vec![1.0; FRAMES];
        v2.sections = sections(true);
        let mut bytes = MAGIC.to_vec();
        bytes.push(2);
        bytes.extend(bincode_serde::encode_to_vec(&v2, config::standard()).unwrap());
        let started = std::time::Instant::now();
        assert!(Chart::decode(&bytes).is_err());
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn serde_on_its_own_gives_a_chart_that_looks_up_and_refuses_a_bad_one() {
        let good = changing();
        let body = bincode_serde::encode_to_vec(&good, config::standard()).unwrap();
        let (back, _): (Chart, usize) =
            bincode_serde::decode_from_slice(&body, config::standard()).unwrap();
        assert_eq!(back.quarter_pos, good.quarter_pos);
        assert_eq!(back.at(6.2), good.at(6.2));
        let mut bad = good.clone();
        bad.meter_segments.clear();
        let body = bincode_serde::encode_to_vec(&bad, config::standard()).unwrap();
        assert!(bincode_serde::decode_from_slice::<Chart, _>(&body, config::standard()).is_err());
    }

    /// 4/4 until the last beat, which is the downbeat of 7/8: from it the song is in 7/8, at the
    /// tempo of the beats before in quarter notes (a beat of 7/8 is a quarter of a second).
    #[test]
    fn a_meter_that_starts_at_the_last_beat_is_the_meter_from_there_on() {
        let mut chart = chart();
        let beat = |t: f64, bar: i64, pos: i64| Beat {
            t,
            bar,
            pos,
            strength: 1.0,
            confidence: 0.8,
        };
        chart.beats = vec![
            beat(0.0, 0, 0),
            beat(0.5, 0, 1),
            beat(1.0, 0, 2),
            beat(1.5, 0, 3),
            beat(2.0, 1, 0),
        ];
        let seg = |start, end, beats_per_bar, num, den| MeterSeg {
            start,
            end,
            beats_per_bar,
            beat_quarter_num: num,
            beat_quarter_den: den,
            confidence: 0.75,
        };
        chart.meter_segments = vec![seg(0.0, 2.0, 4, 1, 1), seg(2.0, 20.0, 7, 1, 2)];
        let chart = Chart::decode(&chart.finish().encode().unwrap()).unwrap();
        let s = chart.at(1.75);
        assert_eq!((s.beats_per_bar, s.bar_quarters), (4.0, 4.0));
        assert!((s.bar - 3.5 / 4.0).abs() < 1e-9);
        for (t, bar) in [(2.0, 1.0), (2.25, 1.0 + 1.0 / 7.0), (2.5, 1.0 + 2.0 / 7.0)] {
            let s = chart.at(t);
            assert_eq!((s.beats_per_bar, s.bar_quarters), (7.0, 3.5), "{t}");
            assert!((s.bar - bar).abs() < 1e-9, "{t}: {}", s.bar);
            assert_eq!(s.meter_confidence, 0.75);
            assert!((s.bpm - 120.0).abs() < 1e-9, "{t}: {}", s.bpm);
            // The quarter notes go on as before, 2 a second, and the grid beats 4 a second.
            assert!((s.beat - (4.0 + (t - 2.0) * 2.0)).abs() < 1e-9, "{t}");
            assert!((s.grid_beat - (4.0 + (t - 2.0) * 4.0)).abs() < 1e-9, "{t}");
        }
        assert_eq!(chart.at(1.75).meter_confidence, 0.75);
    }

    #[test]
    fn the_meter_confidence_is_that_of_the_segment() {
        let chart = changing();
        // The segments of `changing` are sure to 0.75, the chart's meter to 0.7.
        assert_eq!(chart.at(2.0).meter_confidence, 0.75);
        let mut chart = chart;
        chart.meter_segments[1].confidence = 0.5;
        assert_eq!(chart.at(6.0).meter_confidence, 0.5);
        assert_eq!(chart.at(2.0).meter_confidence, 0.75);
        // Also with no beats.
        chart.beats.clear();
        let chart = chart.finish();
        assert_eq!(chart.at(6.0).meter_confidence, 0.5);
    }

    #[test]
    fn a_bundle_without_usable_segments_reads_as_quarter_note_beats() {
        let mut bundle = chart_analyzer::analyze_bundle(&[0.0; 4410]);
        bundle.motion.meter_segments.clear();
        let chart = Chart::from_bundle(&bundle);
        assert_eq!(chart.meter_segments.len(), 1);
        assert_eq!(chart.meter_segments[0].quarters(), 1.0);
        // So does a bundle that is not whole (a curve of the wrong length), though its segments
        // are fine.
        let mut bundle = chart_analyzer::analyze_bundle(&[0.0; 4410]);
        bundle.motion.meter_segments[0].beat_quarter_num = 1;
        bundle.motion.meter_segments[0].beat_quarter_den = 2;
        bundle.curves.loudness.push(0.5);
        assert!(bundle.validate().is_err());
        let chart = Chart::from_bundle(&bundle);
        assert_eq!(chart.meter_segments[0].quarters(), 1.0);
    }

    #[test]
    fn an_unknown_version_or_a_bad_prefix_is_refused() {
        let mut bytes = chart().encode().unwrap();
        for version in [0, 1, VERSION + 1, u8::MAX] {
            bytes[4] = version;
            assert!(Chart::decode(&bytes).is_err(), "version {version}");
        }
        assert!(Chart::decode(b"\xFFRCH").is_err());
        assert!(Chart::decode(b"\xFFRCX\x03").is_err());
        assert!(Chart::decode(b"\xFF").is_err());
        // A motion octave out of range is refused, the extremes of `i32` among them.
        for octave in [
            i32::MIN,
            i32::MAX,
            -(MOTION_OCTAVE_MAX + 1),
            MOTION_OCTAVE_MAX + 1,
        ] {
            let mut json: serde_json::Value = serde_json::from_str(CHART).unwrap();
            json["tempo"]["motion_octave"] = octave.into();
            let chart = Chart::from_analysis(serde_json::from_value(json).unwrap());
            assert!(Chart::decode(&chart.encode().unwrap()).is_err(), "{octave}");
        }
    }

    #[test]
    fn the_loudness_range_and_the_new_curves_round_trip_and_bad_values_are_refused() {
        let mut json: serde_json::Value = serde_json::from_str(CHART).unwrap();
        json["lra"] = 7.5.into();
        json["curves"]["harmonic_change"] = serde_json::json!([0.0, 1.5]);
        json["curves"]["note_density"] = serde_json::json!([2.0, 3.0]);
        json["curves"]["swell"] = serde_json::json!([0.0, -0.5]);
        json["curves"]["drum_weight"] = serde_json::json!([1.0, 0.5]);
        let chart = Chart::from_analysis(serde_json::from_value(json).unwrap());
        let bytes = chart.encode().unwrap();
        let back = Chart::decode(&bytes).unwrap();
        assert_eq!(back.lra, 7.5);
        assert_eq!(back.curves.harmonic_change, vec![0.0, 1.5]);
        assert_eq!(back.curves.swell, vec![0.0, -0.5]);
        assert_eq!(back.encode().unwrap(), bytes);
        // A loudness range that is negative or not a number, and a curve value that is not a
        // number, are refused.
        for lra in [-0.5, f64::NAN, f64::INFINITY] {
            let mut bad = chart.clone();
            bad.lra = lra;
            assert!(Chart::decode(&bad.encode().unwrap()).is_err(), "lra {lra}");
        }
        for which in 0..4 {
            for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                let mut bad = chart.clone();
                let c = &mut bad.curves;
                [
                    &mut c.harmonic_change,
                    &mut c.note_density,
                    &mut c.swell,
                    &mut c.drum_weight,
                ][which][1] = value;
                assert!(
                    Chart::decode(&bad.encode().unwrap()).is_err(),
                    "curve {which} {value}"
                );
            }
        }
    }

    #[test]
    fn beats_and_bars_follow_the_chart() {
        let s = chart().at(1.75);
        assert!((s.beat - 1.5).abs() < 1e-9);
        assert!((s.bar - 1.5 / 4.0).abs() < 1e-9);
        assert!((s.bpm - 120.0).abs() < 1e-9);
        assert_eq!(s.beat_confidence, 0.8);
        // The downbeat of bar 1 is a whole bar.
        assert!((chart().at(3.0).bar - 1.0).abs() < 1e-9);
        // Before the first beat the grid is extrapolated.
        assert!((chart().at(0.5).beat + 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_chart_without_beats_silences_the_trackers_beat() {
        let live = Rhythm {
            bpm: 120.0,
            beat: 30.0,
            confidence: 0.9,
            kick: 0.4,
            ..Default::default()
        };
        // Without a chart there is no beat, whatever the tracker thinks, but its levels and
        // onsets stay.
        let alone = trusted_rhythm(live, None);
        assert_eq!((alone.bpm, alone.beat, alone.confidence), (0.0, 0.0, 0.0));
        assert_eq!(alone.kick, live.kick);
        let with = ChartState {
            bpm: 100.0,
            beat: 5.5,
            beat_confidence: 0.7,
            ..Default::default()
        };
        let r = trusted_rhythm(live, Some(&with));
        assert_eq!(
            (r.bpm, r.beat, r.confidence, r.kick),
            (100.0, 5.5, 0.7, 0.4)
        );
        let r = trusted_rhythm(live, Some(&ChartState::default()));
        assert_eq!((r.bpm, r.beat, r.confidence, r.kick), (0.0, 0.0, 0.0, 0.4));
    }

    #[test]
    fn sections_tell_what_is_coming() {
        let s = chart().at(6.5);
        assert_eq!(
            (s.section, s.section_label, s.section_energy),
            (0.0, 0.0, 0.3)
        );
        assert_eq!((s.next_label, s.next_energy), (1.0, 0.9));
        assert!((s.section_left - 1.5).abs() < 1e-9 && (s.section_time - 6.5).abs() < 1e-9);
        let s = chart().at(10.0);
        assert_eq!((s.section, s.section_label, s.next_energy), (1.0, 1.0, 0.9));
    }

    #[test]
    fn the_biggest_rise_after_the_coming_section_start_is_known() {
        // Energies 0.3, 0.9, 0.5, 0.8: the boundaries rise by 0.6, -0.4 and 0.3.
        let text = CHART.replace(
            r#"{"start": 8, "end": 20, "label": "B", "energy": 0.9, "repeat": 0, "confidence": 0.6}"#,
            r#"{"start": 8, "end": 12, "label": "B", "energy": 0.9, "repeat": 0, "confidence": 0.6},
            {"start": 12, "end": 16, "label": "C", "energy": 0.5, "repeat": 0, "confidence": 0.6},
            {"start": 16, "end": 20, "label": "D", "energy": 0.8, "repeat": 0, "confidence": 0.6}"#,
        );
        let chart = Chart::from_analysis(serde_json::from_str(&text).unwrap());
        // Before the first start: the later boundaries are 0.9 to 0.5 and 0.5 to 0.8.
        assert!((chart.at(6.0).later_rise - 0.3).abs() < 1e-9);
        // Before the second: only 0.5 to 0.8 is left; before the third and in the last, none.
        assert!((chart.at(10.0).later_rise - 0.3).abs() < 1e-9);
        assert_eq!(chart.at(14.0).later_rise, 0.0);
        assert_eq!(chart.at(18.0).later_rise, 0.0);
    }

    #[test]
    fn onsets_fade_and_the_lead_has_one() {
        let at = |t| chart().at(t);
        assert!((at(1.0).events[0] - 0.8).abs() < 1e-9);
        assert!((at(1.12).events[0] - 0.8 * (-1.0f64).exp()).abs() < 1e-9);
        assert_eq!(at(0.9).events[0], 0.0);
        assert_eq!(at(1.0).lead, 1.0);
        assert_eq!(at(1.0).lead_event, at(1.0).events[0]);
        // No lead in the second section, though the harmonic stream has an onset there.
        assert_eq!((at(9.0).lead, at(9.0).lead_event), (0.0, 0.0));
        assert!((at(9.0).events[3] - 1.0).abs() < 1e-9);
    }

    /// A chart of `bpm` quarter notes a minute with `per_bar` beats to the bar, the sections
    /// `(start, end, energy)`, the feel curve of each section `feels[i]` Hz, the song's feel
    /// `song_feel` and the song's drum weight, all from its first beat.
    pub(super) fn geared(
        sections: &[(f64, f64, f64)],
        feels: &[f64],
        bpm: f64,
        song_feel: f64,
        drums: f64,
        per_bar: i64,
    ) -> Chart {
        use crate::scene::fixtures::chart_paced;
        let mut chart = chart_paced(sections, bpm, song_feel);
        let end = sections.last().map_or(0.0, |s| s.1);
        let count = (end * bpm / 60.0) as i64;
        chart.beats = (0..count)
            .map(|i| Beat {
                t: i as f64 * 60.0 / bpm,
                bar: i / per_bar,
                pos: i % per_bar,
                strength: 1.0,
                confidence: 0.9,
            })
            .collect();
        chart.meter_segments = vec![MeterSeg {
            start: 0.0,
            end,
            beats_per_bar: per_bar as u32,
            beat_quarter_num: 1,
            beat_quarter_den: 1,
            confidence: 0.9,
        }];
        chart.curves.hop = 0.5;
        chart.curves.feel = (0..=(end / 0.5) as usize)
            .map(|k| {
                let t = k as f64 * 0.5;
                let j = sections.iter().rposition(|s| s.0 <= t).unwrap_or(0);
                feels[j]
            })
            .collect();
        chart.song_feel = song_feel;
        chart.drum_weight = drums;
        chart.finish()
    }

    /// The index of the first beat from `from` on that is not shown slow.
    fn first_fast(chart: &Chart, from: usize) -> Option<usize> {
        (from..chart.beats.len()).find(|&i| !chart.beat_slow[i])
    }

    #[test]
    fn feels_slow_draws_the_line_for_the_songs_it_is_meant_for() {
        for (bpm, feel, drums, want) in [
            (169.4, 3.11, 1.0, true),
            (178.18, 2.91, 1.0, true),
            (166.76, 7.06, 1.0, false),
            (174.0, 6.16, 1.0, false),
            (140.0, 3.8, 1.0, false),
            (139.9, 3.0, 1.0, false),
            (140.0, 3.0, 1.0, true),
            (130.0, 3.0, 0.2, true),
            (120.0, 3.0, 0.0, true),
            (119.9, 3.0, 0.0, false),
            (129.8, 3.0, 0.49, true),
            (129.7, 3.0, 0.49, false),
            (130.0, 3.0, 0.5, true),
            (129.9, 3.0, 0.5, false),
            (119.9, 3.0, 0.2, false),
            (130.0, 3.5, 0.2, false),
            (130.0, 3.49, 0.2, true),
            (f64::NAN, 3.0, 1.0, false),
            (170.0, f64::NAN, 1.0, false),
            (f64::INFINITY, 3.0, 1.0, false),
            (170.0, 0.0, 1.0, false),
            (170.0, -1.0, 1.0, false),
            (170.0, 3.0, f64::NAN, false),
            (f64::NAN, f64::NAN, f64::NAN, false),
        ] {
            assert_eq!(feels_slow(bpm, feel, drums), want, "{bpm} {feel} {drums}");
        }
    }

    #[test]
    fn a_slow_song_keeps_its_gear_in_every_section() {
        let sections = [(0.0, 20.0, 0.5), (20.0, 40.0, 0.5), (40.0, 60.0, 0.5)];
        let chart = geared(&sections, &[3.1, 4.7, 3.1], 169.0, 3.1, 1.0, 4);
        assert!(chart.beat_slow.iter().all(|&g| g));
        assert_eq!(chart.visual_pace_divisor(), 2);
        for t in [5.0, 30.0, 50.0] {
            assert_eq!(chart.at(t).visual_pace_divisor, 2, "{t}");
        }
        // The count is the whole-song one: half a visual beat to each beat, from the first.
        let (mut vb, mut vq) = (0.0f64, 0.0f64);
        for i in 0..chart.beats.len() {
            assert_eq!(chart.visual_beat_pos[i].to_bits(), vb.to_bits(), "{i}");
            assert_eq!(chart.visual_quarter_pos[i].to_bits(), vq.to_bits(), "{i}");
            vb += 0.5;
            vq += 0.5;
        }
    }

    #[test]
    fn a_fast_song_halves_a_slow_intro_and_switches_on_a_downbeat() {
        let sections = [(0.0, 25.5, 0.5), (25.5, 76.5, 0.9)];
        let chart = geared(&sections, &[1.5, 5.5], 170.0, 4.8, 1.0, 4);
        let slow = &chart.beat_slow;
        assert!(chart.visual_pace_slow);
        let first = first_fast(&chart, 0).unwrap();
        assert_eq!(chart.beats[first].pos, 0, "the gear changes on a downbeat");
        assert!(slow[..first].iter().all(|&g| g), "the intro is slow");
        assert!(slow[first..].iter().all(|&g| !g), "the chorus is not");
        assert!(chart.beats[first - 1].t > 25.0 && chart.beats[first].t < 27.5);
        let pos = &chart.visual_beat_pos;
        assert!(pos.windows(2).all(|w| w[1] > w[0]));
        assert!(chart.visual_quarter_pos.windows(2).all(|w| w[1] > w[0]));
        for (i, b) in chart.beats.iter().enumerate() {
            if b.pos == 0 {
                let d = f64::from(seg_divisor(4, slow[i]));
                let q = chart.visual_quarter_pos[i];
                assert_eq!(q.fract(), 0.0, "{i}");
                assert_eq!((q / (4.0 / d)).fract(), 0.0, "bar {i} at {q}");
            }
        }
        // The intro is a third of the song: the song as a whole is not shown slow.
        assert_eq!(chart.visual_pace_divisor(), 1);
        assert_eq!(chart.at(10.0).visual_pace_divisor, 2);
        assert_eq!(chart.at(50.0).visual_pace_divisor, 1);
        assert_eq!(chart.at(10.0).section_feel, 1.5);
        assert_eq!(chart.at(50.0).section_feel, 5.5);
    }

    #[test]
    fn a_switch_back_to_the_full_beat_waits_for_a_whole_bar_of_the_new_meter() {
        // 4/4: a bar is 4 quarter notes, and 2 in halves. 19 slow bars is 38 quarter notes, not
        // a whole number of the full bars: the change waits one bar (at most 4 / 2 - 1).
        let sections = [(0.0, 26.82, 0.5), (26.82, 70.0, 0.9)];
        let chart = geared(&sections, &[1.5, 5.5], 170.0, 4.8, 1.0, 4);
        let first = first_fast(&chart, 0).unwrap();
        assert_eq!(first, 20 * 4, "bar 20, one bar after the one that asks");
        assert_eq!(chart.visual_quarter_pos[first], 40.0);
        // 3/4 in thirds into full beats: a bar of the new gear is 3 quarter notes, and the slow
        // bars are 1 each. 22 slow bars wait two bars (3 / 1 - 1).
        let sections = [(0.0, 26.4, 0.5), (26.4, 60.0, 0.9)];
        let chart = geared(&sections, &[1.5, 5.5], 150.0, 4.8, 1.0, 3);
        let first = first_fast(&chart, 0).unwrap();
        assert_eq!(first, 24 * 3, "bar 24, two bars after the one that asks");
        assert_eq!(chart.visual_quarter_pos[first], 24.0);
        assert_eq!(chart.beats[first].pos, 0);
        assert_eq!(chart.visual_beat_pos[first], 24.0);
        assert!(chart.beat_slow[..first].iter().all(|&g| g));
        // The count never goes back, and the thirds are whole at each downbeat.
        assert!(chart.visual_beat_pos.windows(2).all(|w| w[1] > w[0]));
    }

    /// [`geared`] with 81 beats of 3/4 (27 bars) at 150 bpm, then 4/4 to the end, the section
    /// changing where the meter does.
    fn geared_waltz_into_four(feels: &[f64]) -> (Chart, usize) {
        let step = 60.0 / 150.0;
        let change_beats = 81;
        let change = change_beats as f64 * step;
        let end = 70.0;
        let sections = [(0.0, change, 0.5), (change, end, 0.9)];
        let mut chart = geared(&sections, feels, 150.0, 4.8, 1.0, 3);
        let count = (end / step) as i64;
        chart.beats = (0..count)
            .map(|i| {
                let (bar, pos) = if i < change_beats {
                    (i / 3, i % 3)
                } else {
                    (27 + (i - change_beats) / 4, (i - change_beats) % 4)
                };
                Beat {
                    t: i as f64 * step,
                    bar,
                    pos,
                    strength: 1.0,
                    confidence: 0.9,
                }
            })
            .collect();
        chart.meter_segments = [(0.0, change, 3), (change, end, 4)]
            .into_iter()
            .map(|(start, end, beats_per_bar)| MeterSeg {
                start,
                end,
                beats_per_bar,
                beat_quarter_num: 1,
                beat_quarter_den: 1,
                confidence: 0.9,
            })
            .collect();
        (chart.finish(), change_beats as usize)
    }

    #[test]
    fn a_change_of_meter_does_not_hold_the_old_gear_for_good() {
        // 27 slow waltz bars (27 quarter notes in all) into a fast four: 27 is never a whole
        // number of the four's bars, and the old rule waited for that for ever.
        let (chart, change) = geared_waltz_into_four(&[1.5, 5.5]);
        assert!(chart.beat_slow[..change].iter().all(|&g| g));
        assert!(chart.beat_slow[change..].iter().all(|&g| !g));
        assert_eq!(chart.beats[change].pos, 0);
        // 81 quarter notes of fast waltz bars into a slow four: slower is always whole.
        let (chart, change) = geared_waltz_into_four(&[5.5, 1.5]);
        assert!(chart.beat_slow[..change].iter().all(|&g| !g));
        assert!(chart.beat_slow[change..].iter().all(|&g| g));
        assert_eq!(chart.visual_quarter_pos[change], 81.0);
        for chart in [chart, geared_waltz_into_four(&[1.5, 5.5]).0] {
            assert!(chart.visual_beat_pos.windows(2).all(|w| w[1] > w[0]));
            assert!(chart.visual_quarter_pos.windows(2).all(|w| w[1] > w[0]));
        }
    }

    #[test]
    fn a_drumless_grid_from_120_bpm_is_slow_and_a_drummed_one_is_not() {
        let sections = [(0.0, 60.0, 0.5)];
        let drumless = geared(&sections, &[3.0], 130.0, 3.0, 0.2, 4);
        assert_eq!(drumless.visual_pace_divisor(), 2);
        assert!(drumless.beat_slow.iter().all(|&g| g));
        let drummed = geared(&sections, &[3.0], 130.0, 3.0, 1.0, 4);
        assert_eq!(drummed.visual_pace_divisor(), 1);
        assert!(!drummed.visual_pace_slow && drummed.beat_slow.is_empty());
        assert!(drummed.visual_beat_pos.is_empty());
    }

    #[test]
    fn a_section_shorter_than_a_feel_window_keeps_the_gear_before_it() {
        let window = chart_analyzer::Params::default().feel_win;
        assert!(window > 6.0 && window <= 8.0);
        let at = |chart: &Chart, t: f64| {
            let i = chart.beats.partition_point(|b| b.t <= t) - 1;
            chart.beat_slow.get(i).copied().unwrap_or(false)
        };
        let sections = [(0.0, 20.0, 0.5), (20.0, 26.0, 0.9), (26.0, 50.0, 0.5)];
        let slow = geared(&sections, &[1.5, 5.5, 1.5], 170.0, 4.8, 1.0, 4);
        assert!(at(&slow, 10.0) && at(&slow, 23.0) && at(&slow, 40.0));
        let fast = geared(&sections, &[5.5, 2.6, 5.5], 170.0, 4.8, 1.0, 4);
        assert!(
            !fast.visual_pace_slow,
            "a short slow stretch does not overturn the song's gear"
        );
        assert!(!at(&fast, 23.0));
    }

    #[test]
    fn a_bar_takes_the_gear_of_the_section_at_its_middle() {
        // 170 bpm in 4/4: a bar is 1.4118 s, bar 20 starts at 28.2353.
        let at_bar = |line: f64| {
            let sections = [(0.0, line, 0.5), (line, 70.0, 0.9)];
            let chart = geared(&sections, &[1.5, 5.5], 170.0, 4.8, 1.0, 4);
            first_fast(&chart, 0).unwrap() / 4
        };
        // The line a hair after a downbeat: that bar is mostly in the new section.
        assert_eq!(at_bar(28.255), 20);
        // The line in the second half of a bar: the next bar is the first of the new section.
        assert_eq!(at_bar(30.846), 22);
    }

    #[test]
    fn audible_smooth_handles_tiny_hop_and_nan_loudness() {
        let mut c = geared(&[(0.0, 20.0, 0.5)], &[4.0], 120.0, 4.0, 1.0, 4);
        c.curves.hop = 1e-300;
        c.curves.loudness = vec![0.5, f64::NAN, 1.0, 0.0];
        c.loudness_p10 = 0.5;
        let c = c.finish();
        assert_eq!(c.audible_smooth.len(), 4);
        assert!(
            c.audible_smooth
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        );
        assert_eq!(audible_of(f64::NAN, 0.5), 0.0);
        assert_eq!(audible_of(0.5, f64::NAN), 0.0);
        assert_eq!(audible_of(f64::INFINITY, 0.5), 0.0);
    }

    #[test]
    fn section_feel_smooth_is_c1_across_boundaries_gaps_and_zero_length_sections() {
        // Three contiguous sections plus a zero-length section and a gap before the fourth.
        let mut c = geared(
            &[
                (0.0, 30.0, 0.5),
                (30.0, 30.0, 0.5),
                (30.0, 50.0, 0.5),
                (50.0, 80.0, 0.5),
                (83.0, 110.0, 0.5),
            ],
            &[2.0, 9.0, 4.0, 6.0, 3.0],
            120.0,
            4.0,
            1.0,
            4,
        );
        // Set feel curve directly so `finish()` derives the intended per-section medians.
        c.curves.hop = 0.5;
        c.curves.feel = (0..=220)
            .map(|k| {
                let t = k as f64 * 0.5;
                if t < 30.0 {
                    2.0
                } else if t < 50.0 {
                    4.0
                } else if t < 80.0 {
                    6.0
                } else {
                    3.0
                }
            })
            .collect();
        let c = c.finish();
        // Check continuity across every boundary (30, 50, 80, 83) and interior.
        let step = 0.05;
        let mut prev = c.section_feel_smooth_at(0.0);
        for k in 1..=(110.0 / step) as usize {
            let t = k as f64 * step;
            let cur = c.section_feel_smooth_at(t);
            assert!(cur.is_finite() && cur > 0.0, "{t}: {cur}");
            assert!((cur - prev).abs() < 0.25, "jump at {t}: {prev} -> {cur}");
            prev = cur;
        }
        // Explicitly check mid-boundaries, zero-length skip, and left/right derivative continuity.
        let at_30 = c.section_feel_smooth_at(30.0);
        let at_50 = c.section_feel_smooth_at(50.0);
        assert!((at_30 - (2.0_f64 * 4.0).sqrt()).abs() < 1e-9, "{at_30}");
        assert!((at_50 - (4.0_f64 * 6.0).sqrt()).abs() < 1e-9, "{at_50}");
        let h = 1e-5;
        for b in [30.0, 50.0, 80.0, 83.0] {
            let dl = (c.section_feel_smooth_at(b) - c.section_feel_smooth_at(b - h)) / h;
            let dr = (c.section_feel_smooth_at(b + h) - c.section_feel_smooth_at(b)) / h;
            assert!(
                (dl - dr).abs() < 1e-3,
                "derivative kink at {b}: {dl} vs {dr}"
            );
        }
        // Gap [80, 83] blends smoothly from 6.0 to 3.0.
        assert!((c.section_feel_smooth_at(81.5) - (6.0_f64 * 3.0).sqrt()).abs() < 1e-9);
        // Tiny sub-1e-9 gap stays at the contiguous midpoint without jumping back to `cur`.
        let mut seam = geared(
            &[(0.0, 30.0, 0.5), (30.0 + 5e-10, 60.0, 0.5)],
            &[2.0, 8.0],
            120.0,
            4.0,
            1.0,
            4,
        );
        seam.curves.hop = 0.5;
        seam.curves.feel = (0..=120)
            .map(|k| if (k as f64 * 0.5) < 30.0 { 2.0 } else { 8.0 })
            .collect();
        let seam = seam.finish();
        assert!(
            (seam.section_feel_smooth_at(30.0 + 2.5e-10) - (2.0_f64 * 8.0).sqrt()).abs() < 1e-9
        );
    }

    #[test]
    fn section_gears_handles_continuous_gate_breakout_unmeasured_and_quiet_sections() {
        // 1. Slow-movement breakout in a `song_slow` symphony (119 BPM slow intro -> 176 BPM Vivace).
        let mut beats = Vec::new();
        let mut t = 0.0;
        let mut i = 0i64;
        while t < 200.0 {
            beats.push(Beat {
                t,
                bar: i / 4,
                pos: i % 4,
                strength: 1.0,
                confidence: 0.9,
            });
            t += if t < 120.0 {
                60.0 / 119.0
            } else {
                60.0 / 176.0
            };
            i += 1;
        }
        let mut sym = geared(
            &[(0.0, 120.0, 0.7), (120.0, 200.0, 0.8)],
            &[2.5, 2.8],
            176.0,
            2.7,
            1.0,
            4,
        );
        sym.beats = beats;
        sym.meter_segments = vec![MeterSeg {
            start: 0.0,
            end: 200.0,
            beats_per_bar: 4,
            beat_quarter_num: 1,
            beat_quarter_den: 1,
            confidence: 0.9,
        }];
        let sym = sym.finish();
        let sym_intervals = sym.beat_intervals();
        assert_eq!(sym.section_gears(&sym_intervals, true), vec![false, true]);

        // 2. Unmeasured middle section inherits prior gear (`slow -> None -> fast => [true, true, false]`).
        let mut mid = geared(
            &[(0.0, 35.0, 0.9), (35.0, 45.0, 0.0), (45.0, 80.0, 0.9)],
            &[1.5, 0.0, 5.5],
            170.0,
            4.8,
            1.0,
            4,
        );
        mid.silent_spans = vec![[35.0, 45.0]];
        let mid = mid.finish();
        let mid_intervals = mid.beat_intervals();
        assert_eq!(
            mid.section_gears(&mid_intervals, false),
            vec![true, true, false]
        );

        // 3. Fast song with a quiet slow section stays normal.
        let mut quiet = geared(
            &[(0.0, 30.0, 0.1), (30.0, 90.0, 0.9)],
            &[2.0, 5.5],
            170.0,
            5.0,
            1.0,
            4,
        );
        quiet.loudness_p10 = 0.5;
        let quiet = quiet.finish();
        let quiet_intervals = quiet.beat_intervals();
        assert_eq!(
            quiet.section_gears(&quiet_intervals, false),
            vec![false, false]
        );

        // 4. Continuous below-gate ramp on a drumless `song_slow` track (`gate = 120`): a brief
        //    117 BPM dip stays slow instead of hitting a `-ln 2` cliff, while a longer 100 BPM
        //    movement cleanly breaks out to normal.
        let drumless_mid = |mid_len: f64, mid_bpm: f64| {
            let end = 120.0 + mid_len;
            let sections = [
                (0.0, 60.0, 0.8),
                (60.0, 60.0 + mid_len, 0.8),
                (60.0 + mid_len, end, 0.8),
            ];
            let mut c = geared(&sections, &[2.5, 2.5, 2.5], 160.0, 2.5, 0.0, 4);
            let mut beats = Vec::new();
            let mut t = 0.0;
            let mut i = 0i64;
            while t < end {
                beats.push(Beat {
                    t,
                    bar: i / 4,
                    pos: i % 4,
                    strength: 1.0,
                    confidence: 0.9,
                });
                let bpm = if t >= 60.0 && t < 60.0 + mid_len {
                    mid_bpm
                } else {
                    160.0
                };
                t += 60.0 / bpm;
                i += 1;
            }
            c.beats = beats;
            c.meter_segments = vec![MeterSeg {
                start: 0.0,
                end,
                beats_per_bar: 4,
                beat_quarter_num: 1,
                beat_quarter_den: 1,
                confidence: 0.9,
            }];
            let c = c.finish();
            let ivs = c.beat_intervals();
            c.section_gears(&ivs, true)
        };
        assert_eq!(drumless_mid(32.0, 117.0), vec![true, true, true]);
        assert_eq!(drumless_mid(100.0, 100.0), vec![true, false, true]);
    }

    #[test]
    fn section_gears_bookend_costs_and_song_slow_floor_hold() {
        // Start bookend: 18 s @ 1.5 Hz gives e[0] = 2.25 * ln 2 (between 1.5 * ln 2 and 3 * ln 2).
        let start = geared(
            &[(0.0, 18.0, 0.8), (18.0, 78.0, 0.8)],
            &[1.5, 5.5],
            170.0,
            4.8,
            1.0,
            4,
        );
        let start_ivs = start.beat_intervals();
        assert_eq!(start.section_gears(&start_ivs, false), vec![false, false]);

        // End bookend: symmetric 60 s @ 5.5 Hz followed by 18 s @ 1.5 Hz.
        let end = geared(
            &[(0.0, 60.0, 0.8), (60.0, 78.0, 0.8)],
            &[5.5, 1.5],
            170.0,
            4.8,
            1.0,
            4,
        );
        let end_ivs = end.beat_intervals();
        assert_eq!(end.section_gears(&end_ivs, false), vec![false, false]);

        // Song-slow floor: an 80 s @ 7.0 Hz middle section stays slow when song_feel is 2.5 Hz.
        let floor = geared(
            &[(0.0, 40.0, 0.8), (40.0, 120.0, 0.8), (120.0, 160.0, 0.8)],
            &[2.5, 7.0, 2.5],
            170.0,
            2.5,
            1.0,
            4,
        );
        let floor_ivs = floor.beat_intervals();
        assert_eq!(
            floor.section_gears(&floor_ivs, true),
            vec![true, true, true]
        );

        // Trailing unmeasured section(s) retain the preceding gear on a terminal tie.
        let mut tail = geared(
            &[(0.0, 35.0, 0.9), (35.0, 50.0, 0.0), (50.0, 65.0, 0.0)],
            &[1.5, 0.0, 0.0],
            170.0,
            4.8,
            1.0,
            4,
        );
        tail.silent_spans = vec![[35.0, 65.0]];
        let tail = tail.finish();
        let tail_ivs = tail.beat_intervals();
        assert_eq!(tail.section_gears(&tail_ivs, false), vec![true, true, true]);

        // Missing-feel fill compares both measured neighbors: [2, 0, 0, 8] -> [2, 2, 8, 8].
        let mut fill = geared(
            &[
                (0.0, 20.0, 0.8),
                (20.0, 40.0, 0.0),
                (40.0, 60.0, 0.0),
                (60.0, 80.0, 0.8),
            ],
            &[2.0, 0.0, 0.0, 8.0],
            120.0,
            4.0,
            1.0,
            4,
        );
        fill.silent_spans = vec![[20.0, 60.0]];
        let fill = fill.finish();
        assert!((fill.section_feel_smooth_at(30.0) - 2.0).abs() < 1e-9);
        assert!((fill.section_feel_smooth_at(50.0) - 8.0).abs() < 1e-9);
    }

    #[test]
    fn a_chart_with_no_feel_or_no_sections_is_paced_as_the_whole_song() {
        let sections = [(0.0, 30.0, 0.5), (30.0, 60.0, 0.9)];
        let mut chart = geared(&sections, &[3.1, 3.1], 170.0, 3.1, 1.0, 4);
        assert_eq!(chart.visual_pace_divisor(), 2);
        chart.curves.feel = vec![];
        chart.song_feel = 0.0;
        let chart = chart.finish();
        assert_eq!(chart.visual_pace_divisor(), 1);
        assert!(chart.beat_slow.is_empty() && chart.section_feel.iter().all(|&f| f == 0.0));
        assert_eq!(chart.at(10.0).section_feel, 0.0);
        let mut chart = geared(&sections, &[3.1, 3.1], 170.0, 3.1, 1.0, 4);
        chart.sections.clear();
        let chart = chart.finish();
        assert_eq!(chart.visual_pace_divisor(), 2);
        assert!(chart.beat_slow.iter().all(|&g| g));
        assert_eq!(chart.at(10.0).section_feel, 0.0);
        // No section and a fast song: nothing is slow.
        let mut chart = geared(&sections, &[5.0, 5.0], 170.0, 5.0, 1.0, 4);
        chart.sections.clear();
        assert!(!chart.finish().visual_pace_slow);
    }

    #[test]
    fn a_fast_grid_that_feels_slow_is_shown_at_half_and_nothing_else_is() {
        use crate::scene::fixtures::chart_paced;
        const SECTIONS: [(f64, f64, f64); 1] = [(0.0, 40.0, 0.5)];
        let divisor = |bpm, feel| {
            let chart = chart_paced(&SECTIONS, bpm, feel);
            let divisor = chart.visual_pace_divisor();
            assert_eq!(chart.at(10.0).visual_pace_divisor, divisor);
            divisor
        };
        // Beethoven's fifth: 178 bpm that feels 2.9 Hz.
        assert_eq!(divisor(170.0, 3.1), 2);
        assert_eq!(divisor(178.0, 2.91), 2);
        assert_eq!(divisor(VISUAL_HALF_BPM, 3.4), 2);
        // A fast song, a slow grid, a chart without a feel, and the edges of both gates.
        assert_eq!(divisor(170.0, 5.0), 1);
        assert_eq!(divisor(120.0, 3.1), 1);
        assert_eq!(divisor(170.0, 0.0), 1);
        assert_eq!(divisor(170.0, VISUAL_HALF_FEEL), 1);
        assert_eq!(divisor(VISUAL_HALF_BPM - 5.0, 3.1), 1);
        // A chart with no beats, and a state that `at` did not make.
        assert_eq!(chart().visual_pace_divisor(), 1);
        assert_eq!(ChartState::default().visual_pace_divisor, 0);
    }

    #[test]
    fn a_version_4_chart_has_its_silence_before_its_visual_pace() {
        // 40 s of 170 bpm that sounds, then 60 s of 100 bpm over silence: the song's tempo is the
        // sounding one, so it is shown slow (its `feel` is 3.1 Hz) and the profile says 170.
        let pinned = from_hex(V4_CHART);
        let mut v4: ChartV4 = decode_whole(&pinned[MAGIC.len() + 1..]).unwrap();
        let mut beats = vec![];
        let mut t = 0.0;
        while t < 100.0 {
            let i = beats.len() as i64;
            beats.push(Beat {
                t,
                bar: i / 4,
                pos: i % 4,
                strength: 1.0,
                confidence: 0.9,
            });
            t += if t < 40.0 { 60.0 / 170.0 } else { 0.6 };
        }
        v4.beats = beats;
        v4.song_feel = 3.1;
        v4.meter_segments = vec![MeterSeg {
            start: 0.0,
            end: 100.0,
            beats_per_bar: 4,
            beat_quarter_num: 1,
            beat_quarter_den: 1,
            confidence: 0.9,
        }];
        v4.anticipation = vec![];
        v4.curves.hop = 0.5;
        v4.curves.loudness = (0..200).map(|i| if i < 80 { 0.8 } else { 0.0 }).collect();
        let mut bytes = MAGIC.to_vec();
        bytes.push(4);
        bytes.extend(bincode_serde::encode_to_vec(&v4, config::standard()).unwrap());
        let chart = Chart::decode(&bytes).unwrap();
        assert!(!chart.silent_spans.is_empty());
        let profile = chart.profile();
        assert!(
            (profile.bpm.unwrap() - 170.0).abs() < 1.0,
            "{:?}",
            profile.bpm
        );
        assert_eq!(chart.visual_pace_divisor(), 2);
        assert_eq!(profile.visual_pace_divisor, 2);
    }

    #[test]
    fn the_divisor_of_a_meter_never_crosses_a_bar() {
        for (beats_per_bar, slow, want) in [
            (4, true, 2),
            (2, true, 2),
            (6, true, 2),
            (3, true, 3),
            (5, true, 1),
            (7, true, 1),
            (4, false, 1),
            (3, false, 1),
        ] {
            assert_eq!(
                seg_divisor(beats_per_bar, slow),
                want,
                "{beats_per_bar} {slow}"
            );
        }
    }

    #[test]
    fn the_visual_beats_of_a_slow_song_are_whole_at_every_downbeat_and_never_go_back() {
        use crate::scene::fixtures::chart_paced;
        // A pickup of one beat (position 3), then 4/4 to 3/4, with a bar cut short between.
        const STEP: f64 = 60.0 / 170.0;
        let mut chart = chart_paced(&[(0.0, 40.0, 0.5)], 170.0, 3.1);
        let beat = |t: f64, bar: i64, pos: i64| Beat {
            t,
            bar,
            pos,
            strength: 1.0,
            confidence: 0.9,
        };
        let mut beats = vec![beat(0.0, 0, 3)];
        let mut t = 0.0;
        let mut next = |bar, pos| {
            t += STEP;
            beat(t, bar, pos)
        };
        for bar in 1..4 {
            beats.extend((0..4).map(|pos| next(bar, pos)));
        }
        // A bar of 4/4 cut after two beats by a change to 3/4.
        beats.extend((0..2).map(|pos| next(4, pos)));
        for bar in 5..8 {
            beats.extend((0..3).map(|pos| next(bar, pos)));
        }
        let end = t + 1.0;
        let mut segs = vec![];
        for (start, stop, beats_per_bar) in [(0.0, STEP * 18.0, 4), (STEP * 18.0, end, 3)] {
            segs.push(MeterSeg {
                start,
                end: stop,
                beats_per_bar,
                beat_quarter_num: 1,
                beat_quarter_den: 1,
                confidence: 0.9,
            });
        }
        chart.beats = beats;
        chart.meter_segments = segs;
        let chart = chart.finish();
        let pos = &chart.visual_beat_pos;
        assert_eq!(pos.len(), chart.beats.len());
        assert!(pos.windows(2).all(|w| w[1] > w[0]), "{pos:?}");
        for (b, p) in chart.beats.iter().zip(pos) {
            if b.pos == 0 {
                assert_eq!(p.fract(), 0.0, "{b:?} at {p}");
            }
        }
        // The pickup starts a half in; the cut bar is rounded up, so the next downbeat is whole.
        assert_eq!(pos[0], 1.5);
        assert_eq!(pos[1], 2.0);
        assert!(chart.visual_quarter_pos.windows(2).all(|w| w[1] > w[0]));
        assert_eq!(chart.at(0.25).visual_pace_divisor, 2);
        assert_eq!(
            chart.at(chart.beats.last().unwrap().t).visual_pace_divisor,
            3
        );
    }

    #[test]
    fn the_latest_onset_is_counted_exactly() {
        let at = |t| chart().at(t).latest[0];
        assert_eq!(at(0.9), LatestOnset::default());
        assert_eq!(
            at(1.0),
            LatestOnset {
                count: 1,
                time: 1.0,
                strength: 0.8
            }
        );
        assert_eq!(at(1.99).count, 1);
        assert_eq!(
            at(2.5),
            LatestOnset {
                count: 2,
                time: 2.0,
                strength: 0.5
            }
        );
    }

    #[test]
    fn curves_are_interpolated() {
        assert!((chart().at(0.25).loudness - 0.5).abs() < 1e-9);
        assert!((chart().at(0.25).feel - 5.0).abs() < 1e-9);
        assert_eq!(chart().at(0.25).song_feel, 5.0);
        assert!((chart().at(0.75).loudness - 0.75).abs() < 1e-9);
        assert_eq!(chart().at(99.0).loudness, 0.5);
    }

    #[test]
    fn a_time_is_silent_in_the_spans_the_chart_carries() {
        let spans = [[1.0, 2.0], [4.0, 5.0]];
        assert!(!silent(&spans, 0.99));
        assert!(silent(&spans, 1.0) && silent(&spans, 1.99));
        assert!(!silent(&spans, 2.0) && !silent(&spans, 3.0));
        assert!(silent(&spans, 4.5) && !silent(&spans, 5.0) && !silent(&spans, 9.0));
        assert!(!silent(&[], 1.0));
    }

    #[test]
    fn the_audible_is_the_loudness_over_its_percentile_and_binary_without_one() {
        assert_eq!(audible_of(0.0, 0.2), 0.0);
        assert!((audible_of(0.1, 0.2) - 0.5).abs() < 1e-12);
        assert_eq!(audible_of(0.2, 0.2), 1.0);
        assert_eq!(audible_of(0.9, 0.2), 1.0);
        // No percentile: heard wherever the music is over the gate.
        assert_eq!((audible_of(0.0, 0.0), audible_of(0.01, 0.0)), (0.0, 1.0));
    }

    /// The percentile is on the scale of the curve it is read against: a song whose loudness
    /// never leaves a narrow band is heard in full from its own 10th percentile up, so the
    /// loudness at the percentile is 1.0 and a frame under it is under 1.0, in a chart of the
    /// version 5 layout and in one made from a chart of an older layout alike.
    #[test]
    fn the_audible_is_one_at_the_percentile_of_a_song_of_narrow_dynamics() {
        let curve: Vec<f64> = (0..200).map(|i| 0.80 + 0.001 * i as f64).collect();
        let mut heard = curve.clone();
        heard.sort_by(f64::total_cmp);
        let p10 = chart_analyzer::np::percentile(&heard, 10.0);
        assert_eq!(audible_of(p10, p10), 1.0);
        assert!(audible_of(p10 * 0.9, p10) < 1.0);
        // V5: the analyzer's percentile of the same curve over its voiced frames.
        let voiced = vec![true; curve.len()];
        let v5 = chart_analyzer::loudness::p10_of_voiced(&curve, &voiced);
        // V4: made from the curve over 0.
        let mut c = chart();
        c.curves.hop = 0.5;
        c.curves.loudness = curve.clone();
        let v4 = c.with_frozen_loudness().loudness_p10;
        assert!((v4 - v5).abs() < 1e-12, "{v4} against {v5}");
        assert_eq!(audible_of(v4, v4), 1.0);
        assert!(audible_of(v4 * 0.9, v4) < 1.0);
    }

    /// A bundle with no section made before the loudness was measured is of the older layout,
    /// though the lengths of its section loudness and its sections are the same (0).
    #[test]
    fn a_bundle_with_no_section_and_no_loudness_fields_is_made_from_its_curve() {
        let mut a = chart_analyzer::Chart::empty(8.0);
        a.sections.clear();
        a.section_loudness_lu.clear();
        a.loudness_p10 = 0.0;
        a.silent_spans.clear();
        a.curves.loudness = [vec![0.0; 4], vec![0.6; 4]].concat();
        a.curves.hop = 1.0;
        let c = Chart::from_analysis(a);
        assert_eq!(c.silent_spans, vec![[0.0, 4.0]]);
        assert!((c.loudness_p10 - 0.6).abs() < 1e-12);
    }

    /// The chart's own silent spans decide what is silent, to the frame: no hold time of the
    /// player's (`SILENT_SPAN`, 1 s, of the row it replaces) comes in.
    #[test]
    fn a_silent_span_of_the_chart_is_silent_to_its_end_and_no_longer() {
        let mut c = chart();
        c.silent_spans = vec![[1.0, 1.25]];
        assert!(!c.at(0.9).silent);
        assert!(c.at(1.0).silent && c.at(1.2).silent);
        assert!(
            !c.at(1.25).silent,
            "SILENT_SPAN keeps no silence of its own"
        );
    }

    /// A chart of version 4 and under is silent where its own curve is 0 (its floor), and only there:
    /// the floor of the curve is the one silence (the visualizer's own SILENT_LOUDNESS is the
    /// analyzer's `Params::silence` of those charts no more, both are gone).
    #[test]
    fn the_silent_floor_is_the_analyzers_silence() {
        let mut c = chart();
        c.curves.hop = 1.0;
        c.curves.loudness = [vec![0.8; 5], vec![0.0; 25], vec![0.3; 5]].concat();
        let c = c.with_frozen_loudness();
        assert_eq!(
            c.silent_spans,
            vec![[5.0, 30.0]],
            "SILENT_LOUDNESS and Params::silence are gone: the curve's 0 is the silence"
        );
        assert_eq!(c.section_loudness_lu, vec![0.0; c.sections.len()]);
        // A dip of one frame, or of less than a second, is no silence; a second of 0 is.
        let mut d = chart();
        d.curves.hop = 0.5;
        d.curves.loudness = [
            vec![0.8; 4],
            vec![0.0; 1],
            vec![0.8; 4],
            vec![0.0; 2],
            vec![0.8; 4],
        ]
        .concat();
        let d = d.with_frozen_loudness();
        assert_eq!(d.silent_spans, vec![[4.5, 5.5]]);
        assert!(!d.at(2.2).silent && d.at(5.0).silent);
    }

    #[test]
    fn a_chart_of_an_older_layout_gets_its_silence_from_its_own_curve() {
        // The fixture's curve is [0, 1, 0.5] every half second: its one frame of 0 is a dip of
        // 0.5 s, shorter than the S weighting's second, so it is no silence.
        assert!(!chart().at(0.0).silent);
        assert!(!chart().at(0.5).silent);
        assert!(!chart().at(1.0).silent);
        let c = chart();
        // Its percentile is that of the curve over 0.
        assert!((c.loudness_p10 - 0.55).abs() < 1e-9, "{}", c.loudness_p10);
    }

    #[test]
    fn the_song_clock_smooths_reports_and_jumps_on_seeks() {
        let start = Instant::now();
        let mut clock = SongClock::default();
        let mut playback = Playback {
            position: Duration::from_secs(10),
            playing: true,
            at: Some(start),
            ..Playback::default()
        };
        assert_eq!(clock.tick(&playback, start), 10.0);
        // A report 40 ms late moves the clock only part of the way.
        let frame = start + Duration::from_millis(16);
        playback.position = Duration::from_millis(9_976);
        let t = clock.tick(&playback, frame);
        assert!(t > 9.976 + 0.016 - 1e-9 && t < 10.016, "{t}");
        // A seek jumps.
        playback.position = Duration::from_secs(60);
        playback.at = Some(frame);
        let t = clock.tick(&playback, frame + Duration::from_millis(16));
        assert!((t - 60.016).abs() < 1e-9, "{t}");
        // Paused, the clock holds.
        playback.playing = false;
        playback.position = Duration::from_secs(61);
        let t1 = clock.tick(&playback, frame + Duration::from_millis(40));
        let t2 = clock.tick(&playback, frame + Duration::from_millis(400));
        assert_eq!(t1, t2);
    }

    #[test]
    fn the_song_clock_shows_a_seek_while_paused_and_does_not_run_on_through_a_pause() {
        let start = Instant::now();
        let mut clock = SongClock::default();
        let mut playback = Playback {
            position: Duration::from_secs(10),
            playing: false,
            at: Some(start),
            ..Playback::default()
        };
        assert_eq!(clock.tick(&playback, start), 10.0);
        // A small seek while paused is shown where it went, not a part of the way.
        playback.position = Duration::from_millis(10_200);
        assert_eq!(
            clock.tick(&playback, start + Duration::from_millis(50)),
            10.2
        );
        // Playing again 20 s later (nothing looked at the clock meanwhile): the clock is where
        // the music is, not 18 s on.
        let resume = start + Duration::from_secs(20);
        playback.playing = true;
        playback.at = Some(resume);
        assert_eq!(clock.tick(&playback, resume), 10.2);
        let t = clock.tick(&playback, resume + Duration::from_millis(16));
        assert!((t - 10.216).abs() < 1e-9, "{t}");
    }

    /// Clicks with a low thump under each, at 120 beats per minute, as a mono 16-bit WAV of
    /// `seconds` in a folder of its own.
    fn write_clicks(name: &str, seconds: usize) -> PathBuf {
        const RATE: u32 = 22050;
        let dir = env::temp_dir().join(format!("visualizer_chart_{name}_{}", std_process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut samples = vec![0i16; seconds * RATE as usize];
        for start in (0..samples.len()).step_by(RATE as usize / 2) {
            for i in 0..2000.min(samples.len() - start) {
                let t = i as f64 / f64::from(RATE);
                let thump = (2.0 * PI * 60.0 * t).sin() * (-t * 30.0).exp();
                let click = if i < 40 { 0.5 } else { 0.0 };
                samples[start + i] = ((thump * 0.8 + click) * 30000.0) as i16;
            }
        }
        let data = samples.len() as u32 * 2;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 0, 1, 0]);
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
        bytes.extend_from_slice(&[2, 0, 16, 0]);
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        for s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        let path = dir.join("clicks.wav");
        fs::write(&path, bytes).unwrap();
        path
    }

    fn playing(path: &Path, position: f64) -> Playback {
        playing_with(path, position, Arc::new(FsIo::new()))
    }

    fn playing_with(path: &Path, position: f64, fsio: Arc<FsIo>) -> Playback {
        Playback {
            source: ChartSource::LocalFile {
                path: path.to_path_buf(),
                fsio: Some(fsio),
                prior: None,
                prior_key: String::new(),
            },
            position: Duration::from_secs_f64(position),
            playing: false,
            at: Some(Instant::now()),
            ..Playback::default()
        }
    }

    /// Ticks until a chart arrives (at most 30 s).
    fn wait_for_chart(follower: &mut ChartFollower, playback: &Playback) -> Option<ChartState> {
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            if let Some(state) = follower.tick(playback, Instant::now()) {
                return Some(state);
            }
            thread::sleep(Duration::from_millis(10));
        }
        None
    }

    #[test]
    fn the_follower_analyses_the_playing_file() {
        let path = write_clicks("follows", 20);
        let mut follower = ChartFollower::new(KeptChart::default());
        let playback = playing(&path, 10.0);
        // The live tracker has the say until the analysis is done.
        assert!(follower.tick(&playback, Instant::now()).is_none());
        let state = wait_for_chart(&mut follower, &playback).expect("no chart in time");
        fs::remove_dir_all(path.parent().unwrap()).ok();
        // What the analyzer gives for it: the clicks' own 120 beats per minute.
        assert!((state.bpm - 120.0).abs() < 1.0, "{}", state.bpm);
        assert!(state.beat > 5.0 && state.beats_per_bar >= 1.0);
    }

    #[test]
    fn the_follower_uses_a_chart_for_the_matching_feed_identity() {
        let mut follower = ChartFollower::new(KeptChart::default());
        let expected = chart();
        let item = ChartItem::LibraryTrack {
            library_id: "library".into(),
            track: "track-current".into(),
        };
        let playback = Playback {
            source: ChartSource::Remote {
                item,
                chart: Some(Arc::new(expected)),
            },
            position: Duration::from_secs(1),
            at: Some(Instant::now()),
            ..Playback::default()
        };

        let state = follower
            .tick(&playback, Instant::now())
            .expect("matching feed chart was not used");
        assert!((state.bpm - 120.0).abs() < 1.0);
        assert!(follower.loading.is_none());
    }

    #[test]
    fn a_remote_item_without_a_chart_does_not_start_local_analysis() {
        let mut follower = ChartFollower::new(KeptChart::default());
        let playback = Playback {
            source: ChartSource::Remote {
                item: ChartItem::LibraryTrack {
                    library_id: "library".into(),
                    track: "track-current".into(),
                },
                chart: None,
            },
            at: Some(Instant::now()),
            ..Playback::default()
        };

        assert!(follower.tick(&playback, Instant::now()).is_none());
        assert!(follower.chart.is_none());
        assert!(follower.loading.is_none());
    }

    #[test]
    fn a_feed_chart_does_not_change_source_inputs() {
        let visualizer = Visualizer::new();
        visualizer.set_inputs(VisualizerInputs::None);
        let item = ChartItem::LibraryTrack {
            library_id: "library".into(),
            track: "track".into(),
        };
        visualizer.set_feed_playback(Some(item.clone()), Duration::ZERO, true);
        visualizer.set_feed_spectrum(&[0.2, 0.8]);
        assert_eq!(visualizer.status().inputs, VisualizerInputs::None);
        visualizer
            .set_feed_chart(item, &chart().encode().unwrap())
            .unwrap();
        assert_eq!(visualizer.status().inputs, VisualizerInputs::None);
    }

    /// A chart of a version this build does not know (a newer one, as an older controller meets
    /// it) is dropped: the controller has no chart for the item, and the scenes have the live
    /// levels and onsets with no beat grid, as a stream with no chart does.
    #[test]
    fn a_feed_chart_of_an_unknown_version_is_dropped_and_leaves_no_beat_grid() {
        let visualizer = Visualizer::new();
        let item = ChartItem::LibraryTrack {
            library_id: "library".into(),
            track: "track".into(),
        };
        visualizer.set_feed_playback(Some(item.clone()), Duration::from_secs(1), false);
        let tick = |visualizer: &Visualizer| {
            ChartFollower::new(KeptChart::default())
                .tick(&crate::lock(&visualizer.shared.playback), Instant::now())
        };
        let live = Rhythm {
            bpm: 120.0,
            beat: 30.0,
            confidence: 0.9,
            kick: 0.4,
            ..Default::default()
        };

        let mut bytes = changing().encode().unwrap();
        bytes[4] = VERSION + 1;
        assert!(visualizer.set_feed_chart(item.clone(), &bytes).is_err());
        let state = tick(&visualizer);
        assert!(state.is_none(), "the chart of an unknown version was used");
        let r = trusted_rhythm(live, state.as_ref());
        assert_eq!((r.bpm, r.beat, r.confidence), (0.0, 0.0, 0.0));
        assert_eq!(r.kick, live.kick);

        // A chart of this version for the same item is used, and a later one of a newer version
        // leaves it alone.
        visualizer
            .set_feed_chart(item.clone(), &changing().encode().unwrap())
            .unwrap();
        let state = tick(&visualizer).expect("the chart of this version was not used");
        assert!(state.bpm > 0.0);
        assert!(visualizer.set_feed_chart(item, &bytes).is_err());
        assert_eq!(tick(&visualizer), Some(state));
    }

    /// A feed chart is decoded before its item is looked at, so an invalid lead stream is
    /// refused for any item and leaves the chart in use alone.
    #[test]
    fn invalid_feed_lead_streams_are_rejected_before_use() {
        let fixture = || {
            let mut chart = chart_analyzer::Chart::empty(2.0);
            chart.curves.loudness = vec![0.4, 0.6];
            chart.curves.feel = vec![4.0, 4.0];
            chart.tempo.feel = 4.0;
            chart.streams.phrase.events = vec![[0.0, 0.8]];
            chart.lead.push(chart_analyzer::chart::LeadSpan {
                start: 0.0,
                end: 2.0,
                stream: Some("low".into()),
            });
            Chart::from_analysis(chart)
        };
        let lead_at = |visualizer: &Visualizer| {
            let mut follower = ChartFollower::new(KeptChart::default());
            follower
                .tick(&crate::lock(&visualizer.shared.playback), Instant::now())
                .map(|state| state.lead)
        };

        let visualizer = Visualizer::new();
        let item = ChartItem::LibraryTrack {
            library_id: "library".into(),
            track: "track".into(),
        };
        // Paused at 0.25 s: the lookups below must not depend on how long the test takes.
        visualizer.set_feed_playback(Some(item.clone()), Duration::from_secs_f64(0.25), false);
        visualizer
            .set_feed_chart(item.clone(), &fixture().encode().unwrap())
            .unwrap();
        assert_eq!(lead_at(&visualizer), Some(1.0));

        // Every lead stream must be finite, whole and in 0..=STREAMS.len(); fractional and
        // non-finite values are as invalid as one past the last stream.
        for stream in [6.0, -1.0, 1.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut malformed = fixture();
            malformed.lead[0].stream = stream;
            let bytes = malformed.encode().unwrap();
            assert!(
                Chart::decode(&bytes).is_err(),
                "lead stream {stream} was decoded"
            );
            // Decoding comes before the item check: a wrong item does not excuse the bytes.
            let wrong = ChartItem::IndependentFile {
                path: "other".into(),
            };
            assert!(
                visualizer.set_feed_chart(wrong, &bytes).is_err(),
                "lead stream {stream} was accepted for a wrong item"
            );
            assert!(
                visualizer.set_feed_chart(item.clone(), &bytes).is_err(),
                "lead stream {stream} was accepted"
            );
            // The chart that was already there still is, and still looks up without panicking.
            assert_eq!(lead_at(&visualizer), Some(1.0));
        }

        // A valid chart for another item is ignored, though it decodes: its lead is the last
        // stream, so using it would show.
        let mut other = fixture();
        other.lead[0].stream = STREAMS.len() as f64;
        visualizer
            .set_feed_chart(
                ChartItem::IndependentFile {
                    path: "other".into(),
                },
                &other.encode().unwrap(),
            )
            .unwrap();
        assert_eq!(lead_at(&visualizer), Some(1.0));

        // 0 (none) and 5 (the last stream, phrase) are valid leads.
        let mut none = fixture();
        none.lead[0].stream = 0.0;
        let state = Chart::decode(&none.encode().unwrap()).unwrap().at(0.25);
        assert_eq!((state.lead, state.lead_event), (0.0, 0.0));

        let mut phrase = fixture();
        phrase.lead[0].stream = STREAMS.len() as f64;
        let state = Chart::decode(&phrase.encode().unwrap()).unwrap().at(0.25);
        assert_eq!(state.lead, 5.0);
        assert!(state.lead_event > 0.0 && state.lead_event == state.events[4]);
    }

    #[test]
    fn no_file_system_or_no_path_means_no_analysis() {
        let path = write_clicks("none", 5);
        let mut follower = ChartFollower::new(KeptChart::default());
        let mut without_source = playing(&path, 1.0);
        without_source.source = ChartSource::LocalFile {
            path: path.clone(),
            fsio: None,
            prior: None,
            prior_key: String::new(),
        };
        assert!(follower.tick(&without_source, Instant::now()).is_none());
        assert!(follower.loading.is_none());
        let mut follower = ChartFollower::new(KeptChart::default());
        let online = Playback {
            source: ChartSource::LocalFile {
                path: PathBuf::new(),
                fsio: Some(Arc::new(FsIo::new())),
                prior: None,
                prior_key: String::new(),
            },
            ..playing(&path, 1.0)
        };
        assert!(follower.tick(&online, Instant::now()).is_none());
        assert!(follower.loading.is_none() && follower.cancel.is_none());
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    /// A streamed track's audio as a test sets it: pending, lost or whole, with the bytes of a
    /// file.
    #[derive(Debug)]
    struct TestAudio {
        id: u64,
        state: Mutex<TestWhole>,
        bytes: Vec<u8>,
    }

    /// The id of the next test audio: each is another download.
    static NEXT_AUDIO: AtomicU64 = AtomicU64::new(1);

    /// Another handle of the same download, as the session makes one when it shows itself again.
    #[derive(Debug)]
    struct SameAudio(Arc<TestAudio>);

    impl WholeAudio for SameAudio {
        fn id(&self) -> u64 {
            self.0.id
        }

        fn whole(&self) -> Whole {
            self.0.whole()
        }

        fn extension(&self) -> Option<String> {
            self.0.extension()
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum TestWhole {
        Pending,
        Ready,
        Lost,
    }

    impl TestAudio {
        fn new(state: TestWhole, path: &Path) -> Arc<Self> {
            Self::with_bytes(state, fs::read(path).unwrap())
        }

        fn with_bytes(state: TestWhole, bytes: Vec<u8>) -> Arc<Self> {
            Arc::new(Self {
                id: NEXT_AUDIO.fetch_add(1, Ordering::Relaxed),
                state: Mutex::new(state),
                bytes,
            })
        }

        fn set(&self, state: TestWhole) {
            *self.state.lock().unwrap() = state;
        }
    }

    impl WholeAudio for TestAudio {
        fn id(&self) -> u64 {
            self.id
        }

        fn whole(&self) -> Whole {
            match *self.state.lock().unwrap() {
                TestWhole::Pending => Whole::Pending,
                TestWhole::Lost => Whole::Lost,
                TestWhole::Ready => {
                    Whole::Ready(Box::new(std::io::Cursor::new(self.bytes.clone())))
                }
            }
        }

        fn extension(&self) -> Option<String> {
            Some("wav".into())
        }
    }

    fn streaming(id: &str, audio: Option<Arc<TestAudio>>, position: f64) -> Playback {
        Playback {
            source: ChartSource::Stream {
                id: id.into(),
                audio: audio.map(|audio| audio as Arc<dyn WholeAudio>),
            },
            position: Duration::from_secs_f64(position),
            playing: false,
            at: Some(Instant::now()),
            ..Playback::default()
        }
    }

    #[test]
    fn a_stream_is_analysed_once_all_of_it_is_there() {
        let path = write_clicks("stream", 20);
        let audio = TestAudio::new(TestWhole::Pending, &path);
        fs::remove_dir_all(path.parent().unwrap()).ok();
        let mut follower = ChartFollower::new(KeptChart::default());

        // The player has no download yet, then one that is still downloading: the live tracker
        // has the say, and nothing is analysed.
        assert!(
            follower
                .tick(&streaming("library/track", None, 10.0), Instant::now())
                .is_none()
        );
        let playback = streaming("library/track", Some(Arc::clone(&audio)), 10.0);
        assert!(follower.tick(&playback, Instant::now()).is_none());
        assert!(follower.loading.is_none() && follower.cancel.is_none());

        // Once all of it is there it is analysed, as a file would be.
        audio.set(TestWhole::Ready);
        let state = wait_for_chart(&mut follower, &playback).expect("no chart in time");
        assert!((state.bpm - 120.0).abs() < 1.0, "{}", state.bpm);
        // The song's name is the stream's id, which its seed is made from.
        assert_eq!(
            follower.chart().map(|(_, _, name)| name).as_deref(),
            Some("library/track")
        );
    }

    #[test]
    fn a_lost_download_is_left_for_the_next_download_of_the_track() {
        let path = write_clicks("lost", 20);
        let lost = TestAudio::new(TestWhole::Lost, &path);
        let next = TestAudio::new(TestWhole::Ready, &path);
        fs::remove_dir_all(path.parent().unwrap()).ok();
        let mut follower = ChartFollower::new(KeptChart::default());

        assert!(
            follower
                .tick(&streaming("library/track", Some(lost), 1.0), Instant::now())
                .is_none()
        );
        assert!(follower.loading.is_none() && follower.analysed_audio.is_some());

        // The track loads again, and the player downloads it anew: that download is analysed.
        let playback = streaming("library/track", Some(next), 1.0);
        assert!(wait_for_chart(&mut follower, &playback).is_some());
    }

    #[test]
    fn another_stream_cancels_the_analysis_and_a_failed_one_is_not_tried_again() {
        let long = write_clicks("stream_long", 600);
        let short = write_clicks("stream_short", 5);
        let first = TestAudio::new(TestWhole::Ready, &long);
        let second = TestAudio::new(TestWhole::Ready, &short);
        for path in [&long, &short] {
            fs::remove_dir_all(path.parent().unwrap()).ok();
        }
        let mut follower = ChartFollower::new(KeptChart::default());
        follower.tick(&streaming("library/a", Some(first), 0.0), Instant::now());
        let cancel = follower.cancel.clone().expect("analysing");
        follower.tick(&streaming("library/b", Some(second), 0.0), Instant::now());
        assert!(
            cancel.load(Ordering::Relaxed),
            "the first stream's analysis went on"
        );
        assert!(follower.loading.is_some());

        // Audio that is no audio fails once, and the same download is not analysed again.
        let noise = TestAudio::with_bytes(TestWhole::Ready, b"not audio at all".to_vec());
        let playback = streaming("library/c", Some(Arc::clone(&noise)), 0.0);
        let mut follower = ChartFollower::new(KeptChart::default());
        follower.tick(&playback, Instant::now());
        let until = Instant::now() + Duration::from_secs(10);
        while follower.loading.is_some() && Instant::now() < until {
            follower.tick(&playback, Instant::now());
            thread::sleep(Duration::from_millis(10));
        }
        assert!(follower.loading.is_none() && follower.chart.is_none());
        follower.tick(&playback, Instant::now());
        assert!(
            follower.loading.is_none(),
            "the failed download was analysed again"
        );
        // Nor through another handle of it, as when the session shows itself again.
        let again = Playback {
            source: ChartSource::Stream {
                id: "library/c".into(),
                audio: Some(Arc::new(SameAudio(noise))),
            },
            ..playback
        };
        follower.tick(&again, Instant::now());
        assert!(
            follower.loading.is_none(),
            "another handle of the failed download was analysed again"
        );
    }

    #[test]
    fn a_new_download_during_the_analysis_of_the_first_is_not_analysed_again() {
        let path = write_clicks("stream_reload", 20);
        let first = TestAudio::new(TestWhole::Ready, &path);
        let second = TestAudio::new(TestWhole::Ready, &path);
        fs::remove_dir_all(path.parent().unwrap()).ok();
        let mut follower = ChartFollower::new(KeptChart::default());
        follower.tick(
            &streaming("library/track", Some(Arc::clone(&first)), 1.0),
            Instant::now(),
        );
        let running = follower
            .cancel
            .clone()
            .expect("analysing the first download");
        // The track loads again while the first download is analysed: the same song, so the
        // analysis goes on, no second one starts, and its chart serves the new download.
        let playback = streaming("library/track", Some(second), 1.0);
        follower.tick(&playback, Instant::now());
        let still = follower.cancel.clone().expect("still analysing");
        assert!(Arc::ptr_eq(&running, &still), "a second analysis started");
        assert!(
            !running.load(Ordering::Relaxed),
            "the first analysis stopped"
        );
        assert_eq!(follower.analysed_audio, Some(first.id));
        assert!(wait_for_chart(&mut follower, &playback).is_some());
        assert_eq!(follower.analysed_audio, Some(first.id));
    }

    #[test]
    fn the_follower_does_not_keep_a_streams_download() {
        let path = write_clicks("stream_unkept", 5);
        let audio = TestAudio::new(TestWhole::Pending, &path);
        fs::remove_dir_all(path.parent().unwrap()).ok();
        let mut follower = ChartFollower::new(KeptChart::default());
        let playback = streaming("library/track", Some(Arc::clone(&audio)), 1.0);
        follower.tick(&playback, Instant::now());
        drop(playback);
        assert_eq!(
            Arc::strong_count(&audio),
            1,
            "the follower holds the download"
        );
        // Nor once it is analysed.
        audio.set(TestWhole::Ready);
        let playback = streaming("library/track", Some(Arc::clone(&audio)), 1.0);
        assert!(wait_for_chart(&mut follower, &playback).is_some());
        drop(playback);
        assert_eq!(Arc::strong_count(&audio), 1);
    }

    #[test]
    fn a_streams_chart_is_kept_without_its_download() {
        let kept = KeptChart::default();
        let path = write_clicks("stream_kept", 5);
        let audio = TestAudio::new(TestWhole::Pending, &path);
        fs::remove_dir_all(path.parent().unwrap()).ok();
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        follower.tick(
            &streaming("library/track", Some(Arc::clone(&audio)), 1.0),
            Instant::now(),
        );
        install(&mut follower, Arc::new(chart()));
        drop(follower);
        // The kept source does not hold the download, whose file would stay.
        assert_eq!(Arc::strong_count(&audio), 1);
        // The visualizer starts again on the same track, through another download of it: the
        // chart is there at once.
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        assert!(
            follower
                .tick(&streaming("library/track", None, 2.0), Instant::now())
                .is_some()
        );
    }

    #[test]
    fn a_new_path_source_or_a_drop_cancels_the_analysis() {
        // Ten minutes take several seconds to analyse.
        let long = write_clicks("long", 600);
        let short = write_clicks("short", 5);
        let mut follower = ChartFollower::new(KeptChart::default());
        follower.tick(&playing(&long, 0.0), Instant::now());
        let first = follower.cancel.clone().expect("analysing");
        assert!(!first.load(Ordering::Relaxed));
        let mut changed_source = playing(&long, 0.0);
        changed_source.source = ChartSource::LocalFile {
            path: long.clone(),
            fsio: Some(Arc::new(FsIo::new())),
            prior: None,
            prior_key: String::new(),
        };
        follower.tick(&changed_source, Instant::now());
        assert!(first.load(Ordering::Relaxed));
        let second = follower.cancel.clone().expect("analysing with new source");
        assert!(!second.load(Ordering::Relaxed));
        follower.tick(&playing(&short, 0.0), Instant::now());
        assert!(second.load(Ordering::Relaxed));
        let third = follower.cancel.clone().expect("analysing");
        assert!(!third.load(Ordering::Relaxed));
        drop(follower);
        assert!(third.load(Ordering::Relaxed));
        for path in [long, short] {
            fs::remove_dir_all(path.parent().unwrap()).ok();
        }
    }

    #[test]
    fn a_chart_is_kept_for_the_next_follower_of_the_same_file() {
        let kept = KeptChart::default();
        let fsio = Arc::new(FsIo::new());
        let (a, b) = (Path::new("/music/a.flac"), Path::new("/music/b.flac"));
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        follower.tick(&playing_with(a, 1.0, Arc::clone(&fsio)), Instant::now());
        install(&mut follower, Arc::new(chart()));
        drop(follower);
        // The visualizer starts again on the same song: the chart is there at once.
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        assert!(
            follower
                .tick(&playing_with(a, 2.0, Arc::clone(&fsio)), Instant::now())
                .is_some()
        );
        assert_eq!(follower.chart().map(|(arrival, _, _)| arrival), Some(1));
        drop(follower);
        // On another song it is not, and it is gone.
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        assert!(
            follower
                .tick(&playing_with(b, 2.0, Arc::clone(&fsio)), Instant::now())
                .is_none()
        );
        assert!(kept.lock().unwrap().is_none());
    }

    #[test]
    fn a_chart_is_not_kept_for_the_same_path_in_another_filesystem() {
        let kept = KeptChart::default();
        let path = Path::new("/music/song.flac");
        let fsio = Arc::new(FsIo::new());
        let expected = Arc::new(chart());
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        follower.tick(&playing_with(path, 1.0, Arc::clone(&fsio)), Instant::now());
        install(&mut follower, Arc::clone(&expected));
        drop(follower);

        // The same path through the same filesystem reuses the chart without analysing.
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        assert!(
            follower
                .tick(&playing_with(path, 2.0, Arc::clone(&fsio)), Instant::now())
                .is_some()
        );
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|chart| Arc::ptr_eq(chart, &expected))
        );
        assert!(follower.loading.is_none());
        drop(follower);

        // The same path through another filesystem is another file: its chart is not reused.
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        let playback = playing_with(path, 2.0, Arc::new(FsIo::new()));
        assert!(follower.tick(&playback, Instant::now()).is_none());
        assert!(follower.chart.is_none());
        assert!(
            follower.cancel.is_some(),
            "the other filesystem's file was not analysed"
        );
        assert!(
            kept.lock().unwrap().is_none(),
            "the kept chart was not consumed"
        );
    }

    /// Gives the follower a chart as an arrival does: for the source it follows now.
    fn install(follower: &mut ChartFollower, chart: Arc<Chart>) {
        follower.chart = Some(chart);
        follower.chart_source = Some(follower.source.kept());
    }

    fn playing_with_key(path: &Path, fsio: &Arc<FsIo>, key: &str) -> Playback {
        let mut playback = playing_with(path, 2.0, Arc::clone(fsio));
        let ChartSource::LocalFile {
            prior, prior_key, ..
        } = &mut playback.source
        else {
            unreachable!()
        };
        *prior = (!key.is_empty()).then(chart_analyzer::SemanticPrior::default);
        *prior_key = key.to_string();
        playback
    }

    #[test]
    fn a_chart_of_the_signal_alone_is_not_kept_for_a_semantic_upgrade_of_the_same_file() {
        // Cold playback (no prior, key ""): the chart of the signal alone is retained. The track's
        // semantic record is upgraded meanwhile; a controller that attaches now plays it with
        // another key and must get a new analysis, not the stale chart.
        let kept = KeptChart::default();
        let path = Path::new("/music/song.flac");
        let fsio = Arc::new(FsIo::new());
        let cold = Arc::new(chart());
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        follower.tick(&playing_with_key(path, &fsio, ""), Instant::now());
        install(&mut follower, Arc::clone(&cold));
        drop(follower);
        assert!(kept.lock().unwrap().is_some(), "the cold chart is retained");

        // The same key: the retained chart.
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        assert!(
            follower
                .tick(&playing_with_key(path, &fsio, ""), Instant::now())
                .is_some()
        );
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &cold))
        );
        assert!(follower.loading.is_none());
        drop(follower);

        // Another key: not the retained chart, and the file is analysed again (with the prior).
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        let upgraded = playing_with_key(path, &fsio, "full_285d:abc");
        assert!(follower.tick(&upgraded, Instant::now()).is_none());
        assert!(follower.chart.is_none());
        assert!(follower.cancel.is_some(), "the upgraded track was analysed");
        assert!(kept.lock().unwrap().is_none());
        drop(follower);

        // And the chart made under the new key is retained under it, not for the old one.
        let upgraded_chart = Arc::new(chart());
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        follower.tick(&upgraded, Instant::now());
        install(&mut follower, Arc::clone(&upgraded_chart));
        drop(follower);
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        assert!(follower.tick(&upgraded, Instant::now()).is_some());
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &upgraded_chart))
        );
    }

    #[test]
    fn an_upgrade_keeps_the_chart_shown_until_the_new_one_arrives() {
        let kept = KeptChart::default();
        let path = Path::new("/music/song.flac");
        let fsio = Arc::new(FsIo::new());
        let cold = Arc::new(chart());
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        follower.tick(&playing_with_key(path, &fsio, ""), Instant::now());
        install(&mut follower, Arc::clone(&cold));

        // The same song under a new key: the cold chart stays and the upgrade is analysed.
        let upgraded = playing_with_key(path, &fsio, "full_285d:abc");
        assert!(follower.tick(&upgraded, Instant::now()).is_some());
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &cold))
        );
        assert!(follower.upgrading && follower.cancel.is_some());

        // A cold task still running when the upgrade comes is dropped: what it sends later is
        // never taken, and the chart does not change.
        let (stale_tx, stale_rx) = channel();
        follower.loading = Some(stale_rx);
        let upgraded2 = playing_with_key(path, &fsio, "full_285d:def");
        follower.tick(&upgraded2, Instant::now());
        assert!(
            stale_tx.send(Some(chart())).is_err(),
            "the receiver was dropped"
        );
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &cold))
        );

        // The upgrade arrives: it replaces the cold chart, with a new arrival number.
        let before = follower.arrivals;
        let (tx, rx) = channel();
        follower.loading = Some(rx);
        let new_chart = chart();
        tx.send(Some(new_chart)).unwrap();
        follower.tick(&upgraded2, Instant::now());
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|c| !Arc::ptr_eq(c, &cold))
        );
        assert_eq!(follower.arrivals, before + 1);
        assert!(!follower.upgrading);

        // A failed upgrade keeps the chart that is shown.
        let shown = follower.chart.clone().unwrap();
        let upgraded3 = playing_with_key(path, &fsio, "full_285d:ghi");
        follower.tick(&upgraded3, Instant::now());
        let (tx, rx) = channel();
        follower.loading = Some(rx);
        tx.send(None).unwrap();
        follower.tick(&upgraded3, Instant::now());
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &shown))
        );

        // Gone before the upgrade arrived: the old chart is not kept under the new key.
        let upgraded4 = playing_with_key(path, &fsio, "full_285d:jkl");
        follower.tick(&upgraded4, Instant::now());
        assert!(follower.upgrading);
        drop(follower);
        // The chart shown was made for the key before: it is kept under that one.
        let guard = kept.lock().unwrap();
        let (source, _) = guard
            .as_ref()
            .expect("kept for the key it was made for (def)");
        assert!(source.same_item(&playing_with_key(path, &fsio, "full_285d:def").source));
        assert!(!source.same_item(&upgraded4.source));
    }

    #[test]
    fn a_cold_task_in_flight_gives_way_to_the_upgraded_kept_chart() {
        let kept = KeptChart::default();
        let path = Path::new("/music/song.flac");
        let fsio = Arc::new(FsIo::new());
        let upgraded = playing_with_key(path, &fsio, "full_285d:abc");
        // A follower with a cold task in flight ...
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        follower.tick(&playing_with_key(path, &fsio, ""), Instant::now());
        let (tx, rx) = channel();
        follower.loading = Some(rx);
        // ... while another follower kept the upgraded chart.
        let kept_chart = Arc::new(chart());
        *kept.lock().unwrap() = Some((upgraded.source.kept(), Arc::clone(&kept_chart)));
        // Handed the upgraded source it takes the kept chart; the cold task's result is never used.
        assert!(follower.tick(&upgraded, Instant::now()).is_some());
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &kept_chart))
        );
        assert!(tx.send(Some(chart())).is_err());
        assert!(follower.loading.is_none() && !follower.upgrading);
    }

    #[test]
    fn an_upgrade_that_did_not_arrive_does_not_keep_the_old_chart_under_the_new_key() {
        let kept = KeptChart::default();
        let path = Path::new("/music/song.flac");
        let fsio = Arc::new(FsIo::new());
        let cold = Arc::new(chart());
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        follower.tick(&playing_with_key(path, &fsio, ""), Instant::now());
        install(&mut follower, Arc::clone(&cold));
        // The upgrade starts (the cold chart stays) and the follower is dropped at once.
        let upgraded = playing_with_key(path, &fsio, "full_285d:abc");
        assert!(follower.tick(&upgraded, Instant::now()).is_some());
        drop(follower);
        // What is kept is the cold chart, under the cold key: not the new one.
        {
            let guard = kept.lock().unwrap();
            let (source, chart) = guard.as_ref().expect("the cold chart is kept");
            assert!(Arc::ptr_eq(chart, &cold));
            assert!(source.same_item(&playing_with_key(path, &fsio, "").source));
            assert!(!source.same_item(&upgraded.source));
        }
        // A follower of the new key does not get it, and analyses the file.
        let mut follower = ChartFollower::new(Arc::clone(&kept));
        assert!(follower.tick(&upgraded, Instant::now()).is_none());
        assert!(follower.chart.is_none());
        assert!(follower.cancel.is_some(), "the new key was analysed");
    }

    #[test]
    fn a_cold_remote_chart_is_overwritten_by_the_upgraded_one() {
        let item = ChartItem::LibraryTrack {
            library_id: "library".into(),
            track: "track-current".into(),
        };
        let remote = |chart: Arc<Chart>| Playback {
            source: ChartSource::Remote {
                item: item.clone(),
                chart: Some(chart),
            },
            position: Duration::from_secs(1),
            at: Some(Instant::now()),
            ..Playback::default()
        };
        let cold = Arc::new(chart());
        let upgraded = Arc::new(chart());
        let mut follower = ChartFollower::new(KeptChart::default());
        assert!(
            follower
                .tick(&remote(Arc::clone(&cold)), Instant::now())
                .is_some()
        );
        assert_eq!(follower.arrivals, 1);
        // The same chart again is no arrival.
        follower.tick(&remote(Arc::clone(&cold)), Instant::now());
        assert_eq!(follower.arrivals, 1);
        // The upgraded chart for the same item takes its place.
        follower.tick(&remote(Arc::clone(&upgraded)), Instant::now());
        assert_eq!(follower.arrivals, 2);
        assert!(
            follower
                .chart
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &upgraded))
        );
    }

    use clock_replay::old_clock;

    const FRAME_RATES: [f64; 4] = [20.0, 30.0, 60.0, 120.0];

    /// `tick` is `tick_with(CLOCK_PULL)` to the bit, over reports that arrive late and early, a seek
    /// and a pause: a fit of `CLOCK_PULL` scores the player's own law.
    #[test]
    fn tick_is_tick_with_the_pull_constant() {
        let base = Instant::now();
        let (mut a, mut b) = (SongClock::default(), SongClock::default());
        let mut pb = Playback {
            playing: true,
            position: Duration::from_secs_f64(10.0),
            at: Some(base),
            ..Playback::default()
        };
        for k in 0..400u32 {
            let now = base + Duration::from_millis(u64::from(k) * 16);
            if k % 6 == 0 {
                pb.position = Duration::from_secs_f64(
                    10.0 + 0.0168 * f64::from(k) + 0.013 * f64::from(k % 4),
                );
                pb.at = Some(now);
            }
            if k == 150 {
                pb.position += Duration::from_secs(40); // a seek
            }
            pb.playing = !(250..270).contains(&k); // a pause
            let (x, y) = (a.tick(&pb, now), b.tick_with(&pb, now, CLOCK_PULL));
            assert_eq!(x.to_bits(), y.to_bits(), "frame {k}");
        }
        // A pull of 1 shows the reported time as it is: no smoothing.
        let mut c = SongClock::default();
        pb.playing = true;
        let now = base + Duration::from_secs(10);
        c.tick_with(&pb, now, 1.0);
        let t = c.tick_with(&pb, now + Duration::from_millis(16), 1.0);
        let reported = pb.position.as_secs_f64()
            + (now + Duration::from_millis(16))
                .duration_since(pb.at.unwrap())
                .as_secs_f64();
        assert!((t - reported).abs() < 1e-9);
    }

    /// What `CLOCK_PULL` is per second, not per frame: a gap of 0.2 s closes to 1 % in the same
    /// time (`ln 0.01 / (60 ln 0.9)` = 0.728 s, to the frame it is read on) at 20, 30, 60 and 120
    /// frames a second; before the eased clock it took 0.728 s at 60 and 1.456 s at 120.
    #[test]
    fn the_song_clock_closes_a_gap_in_the_same_time_at_every_frame_rate() {
        let t_one_percent = 0.01f64.ln() / (60.0 * (1.0 - CLOCK_PULL).ln());
        let mut took = vec![];
        for fps in FRAME_RATES {
            let mut p = clock_replay::Player::new(fps, 0.0);
            p.play(2.0);
            // A report 0.2 s ahead of the clock (under SEEK_THRESHOLD: a follow, not a seek).
            p.seek(p.t + 10.0 + 0.2);
            p.play(2.0);
            let arrival = p.seek_arrival;
            let before = p.frames.iter().rposition(|f| f.t < arrival).unwrap();
            let gap = |f: &clock_replay::Frame| (f.reported - f.shown).abs();
            let done = p.frames[before + 1..]
                .iter()
                .position(|f| gap(f) <= 0.002)
                .unwrap();
            let time = (done + 1) as f64 / fps;
            assert!(
                time >= t_one_percent - 1e-9 && time < t_one_percent + 1.0 / fps + 1e-9,
                "{fps} fps: {time} s against {t_one_percent}"
            );
            took.push(time);
        }
        for t in &took {
            assert!((t - took[0]).abs() <= 1.0 / 20.0 + 1e-9, "{took:?}");
        }
    }

    /// The frames outside `[0, HIT_MAX_FRAME]` of a shown-time series: a step back or one over
    /// the bound, the frames on which a hit or a counter would refuse the step.
    pub(super) fn rejected_steps(frames: &[clock_replay::Frame], shown: &[f64]) -> Vec<usize> {
        use crate::scene::signals::HIT_MAX_FRAME;
        (1..frames.len())
            .filter(|&i| !(0.0..=HIT_MAX_FRAME).contains(&(shown[i] - shown[i - 1])))
            .collect()
    }

    /// The replay of the two clock tests: reports 100 ms apart, each up to 10 ms late or early
    /// (really both ways), a +5 s seek and then a -2 s one.
    fn two_seeks(fps: f64) -> (clock_replay::Player, [usize; 2]) {
        let mut p = clock_replay::Player::new(fps, 0.01);
        p.play(3.0);
        p.seek(p.t + 10.0 + 5.0);
        let first = p.seek_arrival;
        p.play(2.0);
        // The music was at t + 15; now it is at t + 13: two seconds back.
        p.seek(p.t + 13.0);
        let second = p.seek_arrival;
        p.play(2.0);
        let seeks = [first, second].map(|a| p.frames.iter().position(|f| f.t >= a).unwrap());
        (p, seeks)
    }

    /// Reports 100 ms apart, each up to 10 ms late or early, a +5 s seek and a -2 s one, at four
    /// frame rates: the clock takes the smooth-pull branch on every frame but the two that carry
    /// a seek (and the first), so there is no false snap; a seek shows in the first frame after the
    /// report that carries it; and only the two seek frames are outside `HIT_MAX_FRAME`.
    #[test]
    fn the_song_clock_makes_no_false_snap_and_finds_a_real_seek_in_one_frame() {
        for fps in FRAME_RATES {
            let (p, want) = two_seeks(fps);
            // The jitter really goes both ways, and by more than a frame at 120 fps in places.
            assert!(p.lateness.iter().any(|&l| l < -0.005), "{fps} fps: early");
            assert!(p.lateness.iter().any(|&l| l > 0.005), "{fps} fps: late");
            assert!(p.lateness.iter().all(|l| l.abs() <= 0.01 + 1e-12));
            // Early and late reports are given to the clock on the first frame at or after the
            // time they arrive, not before and not on the frame of their nominal time: that frame
            // has the report's own position and arrival.
            for (name, picked) in [("early", -1.0), ("late", 1.0)] {
                let mut seen = 0;
                for (k, d) in p.deliveries.iter().enumerate() {
                    let r = d.report;
                    let last_of_frame = p.deliveries.get(k + 1).is_none_or(|n| n.frame != d.frame);
                    if r.late * picked < 0.003 || r.arrival <= 0.0 || !last_of_frame {
                        continue;
                    }
                    seen += 1;
                    let (frame, before) = (&p.frames[d.frame], &p.frames[d.frame - 1]);
                    assert!(
                        frame.t >= r.arrival && before.t < r.arrival,
                        "{fps} fps {name}"
                    );
                    // (to the nanosecond: the clock takes `Duration`s)
                    assert!(
                        (frame.at - r.arrival).abs() < 1e-8,
                        "{fps} fps {name}: {r:?}"
                    );
                    assert!(
                        (frame.position - r.position).abs() < 1e-8,
                        "{fps} fps {name}: {r:?}"
                    );
                    assert!(
                        before.at < r.arrival,
                        "{fps} fps {name}: not seen a frame early"
                    );
                    // By the frame of the nominal time an early report is seen already; a late one is not
                    // seen before it.
                    let nominal = p
                        .frames
                        .iter()
                        .position(|f| f.t >= r.sent)
                        .unwrap_or(usize::MAX);
                    let ok = if picked < 0.0 {
                        d.frame <= nominal
                    } else {
                        d.frame >= nominal
                    };
                    assert!(ok, "{fps} fps {name}: {r:?}");
                }
                assert!(seen > 3, "{fps} fps: {seen} {name} reports");
            }
            let mut smooth = 0;
            let mut snapped = vec![];
            for i in 1..p.frames.len() {
                let (prev, f) = (&p.frames[i - 1], &p.frames[i]);
                let pull = clock_replay::smooth_pull(prev, f);
                // 1e-9: the clock reads time in whole nanoseconds, the replay in f64 seconds.
                if (f.shown - pull).abs() < 1e-9 {
                    smooth += 1;
                } else {
                    assert!((f.shown - f.reported).abs() < 1e-9, "{fps} fps: {f:?}");
                    snapped.push(i);
                }
            }
            assert_eq!(snapped, want, "{fps} fps: the frames that did not follow");
            assert_eq!(smooth, p.frames.len() - 1 - want.len(), "{fps} fps");
            // The seek frames really jump: +5 s and -2 s.
            let jump = |i: usize| p.frames[i].shown - p.frames[i - 1].shown;
            assert!(jump(want[0]) > 4.9 && jump(want[1]) < -1.9, "{fps} fps");
            // The frames outside [0, HIT_MAX_FRAME] are the seek frames, the same set as before.
            let new: Vec<f64> = p.frames.iter().map(|f| f.shown).collect();
            let old = clock_replay::old_series(&p.frames);
            assert_eq!(rejected_steps(&p.frames, &new), want, "{fps} fps");
            assert_eq!(
                rejected_steps(&p.frames, &old),
                rejected_steps(&p.frames, &new),
                "{fps} fps: the old clock's set"
            );
        }
    }

    /// At 60 frames a second the clock is the old one: 0.1 of the gap a frame is `1 - 0.9^1`, and
    /// `1 - 0.9` is `0.1` to 2 ULP (not exactly), so over reports with jitter both ways and two
    /// seeks (+5 s, -2 s) the two differ by that and by the clock's whole nanoseconds, under 1e-9.
    #[test]
    fn the_song_clock_at_60_fps_is_the_old_clock() {
        let (p, _) = two_seeks(60.0);
        let old = clock_replay::old_series(&p.frames);
        let worst = p
            .frames
            .iter()
            .zip(&old)
            .map(|(f, old)| (old - f.shown).abs())
            .fold(0.0f64, f64::max);
        assert!(worst < 1e-9, "{worst}");
        // The weights, exactly: 1 - 0.9 is within 2 ULP of 0.1.
        let ulp = 0.1f64.next_up() - 0.1;
        assert!(((1.0 - (1.0 - CLOCK_PULL)) - CLOCK_PULL).abs() <= 2.0 * ulp);
        assert!(((1.0 - (1.0 - CLOCK_PULL).powf(1.0)) - CLOCK_PULL).abs() <= 2.0 * ulp);
    }

    /// The first frame after a pause shows where the music is, whatever the clock showed last,
    /// on the four ways a pause goes: the paused loop looking every 50 ms for a long time, a pause
    /// too short for the clock to go stale, a seek made while paused (a small one, which the
    /// old clock smoothed, and a big one), and a pause nothing looked at.
    #[test]
    fn the_song_clock_shows_the_music_on_the_first_frame_after_a_pause() {
        for fps in FRAME_RATES {
            let paths: [(&str, f64, f64, Option<f64>); 5] = [
                ("polled 50 ms for 2 s", 2.0, 0.05, None),
                ("a short pause", 0.12, 0.05, None),
                ("a small seek while paused", 1.0, 0.05, Some(0.2)),
                ("a big seek while paused", 1.0, 0.05, Some(5.0)),
                ("nothing looked", 5.0, 0.0, None),
            ];
            for (name, secs, poll, seek) in paths {
                let mut p = clock_replay::Player::new(fps, 0.01);
                p.play(2.0);
                let before = *p.frames.last().unwrap();
                p.pause(secs, poll);
                let here = p.frames.last().unwrap().reported;
                let to = seek.map(|by| here.max(before.reported) + by);
                if let Some(to) = to {
                    p.seek(to);
                }
                let first = p.resume(to);
                assert!(
                    (first.shown - first.reported).abs() < 1e-12,
                    "{fps} fps, {name}: {first:?}"
                );
                if seek == Some(0.2) {
                    // What the old clock gave there: a pull back of nine tenths of the gap.
                    let last = p.frames[p.frames.len() - 2];
                    let old = old_clock(Some((last.shown, last.t)), &first);
                    assert!((old - first.reported).abs() > 0.01, "the old clock {old}");
                }
                // And it goes on as a follow, not a snap.
                p.play(0.5);
                let after = &p.frames[p.frames.len() - 10..];
                for w in after.windows(2) {
                    assert!(
                        ((w[1].shown - w[0].shown) - (w[1].t - w[0].t)).abs() < 0.02,
                        "{fps} fps, {name}: {w:?}"
                    );
                }
            }
        }
    }

    /// `SEEK_THRESHOLD`: a regression test of today's value. What it shows: in normal play the
    /// player's report is within 0.1 s of the clock (its report step) and a frame is at most a few
    /// hundredths of a second after the last, so the largest normal gap is about 0.15 s; a seek
    /// moves by a second or more. 0.3 s lies strictly between. Both ends, through
    /// `SongClock::tick`: a report 0.299 s ahead is followed smoothly and one 0.301 s ahead is
    /// taken as a seek (shown = reported); a frame 0.299 s after the last runs on at the wall
    /// clock's pace and one 0.301 s after is shown as reported.
    #[test]
    fn seek_threshold_guard_bounds() {
        assert_eq!(SEEK_THRESHOLD, 0.3);
        let t0 = Instant::now();
        let playback = |position: f64, at: Instant| Playback {
            position: Duration::from_secs_f64(position),
            playing: true,
            at: Some(at),
            ..Playback::default()
        };
        // A report that is `gap` seconds from where the clock is, one frame later.
        let after_report = |gap: f64| {
            let mut clock = SongClock::default();
            assert_eq!(clock.tick(&playback(10.0, t0), t0), 10.0);
            let now = t0 + Duration::from_millis(16);
            (clock.tick(&playback(10.016 + gap, now), now), 10.016 + gap)
        };
        let (shown, reported) = after_report(0.299 - 0.016);
        assert!(shown < reported - 0.2, "SEEK_THRESHOLD 0.299: {shown}");
        let (shown, reported) = after_report(0.301 - 0.016);
        assert_eq!(shown, reported, "SEEK_THRESHOLD 0.301");
        // The time since the clock was looked at.
        let after_wait = |wait: f64| {
            let mut clock = SongClock::default();
            let report = playback(10.0, t0);
            clock.tick(&report, t0);
            let now = t0 + Duration::from_secs_f64(wait);
            (clock.tick(&report, now), 10.0 + wait)
        };
        let (shown, reported) = after_wait(0.299);
        assert!((shown - reported).abs() < 1e-9, "SEEK_THRESHOLD wait 0.299");
        // 0.301 s later with the report agreeing: reported either way, so test the branch by a
        // clock that had run ahead of the report by 0.2 s.
        let mut clock = SongClock::default();
        let mut report = playback(10.0, t0);
        clock.tick(&report, t0);
        report.position = Duration::from_secs_f64(9.8);
        let late = t0 + Duration::from_secs_f64(0.301);
        assert_eq!(
            clock.tick(&report, late),
            9.8 + 0.301,
            "SEEK_THRESHOLD wait 0.301"
        );
        let mut clock = SongClock::default();
        clock.tick(&playback(10.0, t0), t0);
        let soon = t0 + Duration::from_secs_f64(0.299);
        let shown = clock.tick(&report, soon);
        // Still a follow: its own pace to 10.299, then the share of the gap that 0.299 s closes
        // (per second, not per frame: `1 - 0.9^(60 * 0.299)`), not the reported time itself.
        let (ahead, reported) = (10.0 + 0.299, 9.8 + 0.299);
        let pull = 1.0 - (1.0 - CLOCK_PULL).powf(60.0 * 0.299);
        assert!(
            (shown - (ahead + (reported - ahead) * pull)).abs() < 1e-9 && shown != reported,
            "SEEK_THRESHOLD wait 0.299 keeps the clock's own pace: {shown}"
        );
    }

    /// The consumer in a normal play: the player reports every 0.1 s and the frames come at 60 Hz
    /// for a minute. The clock never takes a report over its own pace (it never jumps).
    #[test]
    fn the_song_clock_in_normal_play_never_takes_a_report_for_a_seek() {
        let t0 = Instant::now();
        let mut clock = SongClock::default();
        let mut last_shown = None;
        let mut reported = (0.0, t0);
        for frame in 0..3600 {
            let now = t0 + Duration::from_secs_f64(f64::from(frame) / 60.0);
            if f64::from(frame) / 6.0 == (f64::from(frame) / 6.0).floor() {
                reported = (f64::from(frame) / 60.0 + 0.01, now);
            }
            let playback = Playback {
                position: Duration::from_secs_f64(reported.0),
                playing: true,
                at: Some(reported.1),
                ..Playback::default()
            };
            let shown = clock.tick(&playback, now);
            if let Some(before) = last_shown {
                let step: f64 = shown - before;
                assert!(
                    (step - 1.0 / 60.0).abs() < 0.01,
                    "frame {frame}: step {step}"
                );
            }
            last_shown = Some(shown);
        }
    }

    /// `MOTION_OCTAVE_MAX`. Domain [1, 126]: the
    /// analyzer writes -1, 0 or 1 (0 in every development chart), and `2^octave` is a normal `f32`
    /// up to 126; 3 lies inside it. Both ends through `Chart::decode`: 3 and -3 are
    /// decoded, 4 and -4 refused.
    #[test]
    fn motion_octave_guard_bounds() {
        assert_eq!(MOTION_OCTAVE_MAX, 3);
        let decoded = |octave: i32| {
            let mut json: serde_json::Value = serde_json::from_str(CHART).unwrap();
            json["tempo"]["motion_octave"] = octave.into();
            let chart = Chart::from_analysis(serde_json::from_value(json).unwrap());
            Chart::decode(&chart.encode().unwrap())
        };
        for octave in [-1, 0, 1, MOTION_OCTAVE_MAX, -MOTION_OCTAVE_MAX] {
            assert!(decoded(octave).is_ok(), "MOTION_OCTAVE_MAX {octave}");
        }
        for octave in [MOTION_OCTAVE_MAX + 1, -(MOTION_OCTAVE_MAX + 1)] {
            assert!(decoded(octave).is_err(), "MOTION_OCTAVE_MAX {octave}");
        }
        // The ends of the note's domain [1, 126], through the same consumer: 1 and -1 lie below
        // the guard and are decoded; 126 and -126, the last exponents at which `2^octave` is
        // still a normal `f32`, lie above it and are refused (so is the first one past them).
        for octave in [1, -1] {
            assert!(decoded(octave).is_ok(), "domain end {octave}");
        }
        for octave in [126, -126, 127, -127] {
            assert!(decoded(octave).is_err(), "domain end {octave}");
        }
        // Why 126: it is the symmetric bound of the normal `f32` exponents (`2^-126` is the smallest
        // normal `f32` and `2^-127` is subnormal; `2^127` is still a normal `f32`). It is the guard's
        // domain end, not the largest octave the consumer can use: the consumer (`signals.rs:549`,
        // `grid * 2f64.powi(octave)`, then stored as an `f32`) overflows to infinity for a `grid`
        // of 220 BPM from octave 121 on, so the exact upper end of the consumer is 120 there.
        assert!(2f32.powi(-126).is_normal() && !2f32.powi(-127).is_normal());
        assert!(2f32.powi(127).is_normal());
        assert!(2f64.powi(-126).is_normal() && 2f64.powi(-127).is_normal());
        assert!((220.0 * 2f64.powi(120)) as f32 <= f32::MAX);
        assert!((220.0 * 2f64.powi(121)) as f32 == f32::INFINITY);
    }

    /// A length prefix of `1 << 40` where the first list of the chart starts.
    fn bomb_prefix() -> Vec<u8> {
        let mut bytes = vec![253];
        bytes.extend((1u64 << 40).to_le_bytes());
        bytes
    }

    #[test]
    fn a_chart_that_claims_more_than_it_may_is_refused_without_allocating() {
        // Version 6: the magic, the version, then a list that says it has 2^40 beats.
        let mut v6 = MAGIC.to_vec();
        v6.push(VERSION);
        v6.extend(bomb_prefix());
        assert!(Chart::decode(&v6).is_err());
        // The feed of an earlier hub: its chart opens with the same list.
        let mut feed = METER_FEED.to_vec();
        feed.extend(bomb_prefix());
        assert!(Chart::decode(&feed).is_err());
        // The layouts before the prefix, and the older versions behind it.
        assert!(Chart::decode(&bomb_prefix()).is_err());
        for version in [2u8, 3, 4, 5] {
            let mut old = MAGIC.to_vec();
            old.push(version);
            old.extend(bomb_prefix());
            assert!(Chart::decode(&old).is_err(), "version {version}");
        }
        // And bytes past the most a chart may have are refused before they are read.
        let big = vec![0u8; MAX_CHART_BYTES + 1];
        let error = Chart::decode(&big).unwrap_err().to_string();
        assert!(error.contains("more than"), "{error}");
        // A chart under the limit still decodes.
        assert!(Chart::decode(&chart().encode().unwrap()).is_ok());
    }

    /// The chart of the tests with `change` made to it, as the feed carries it.
    fn decoded_with(change: impl FnOnce(&mut Chart)) -> anyhow::Result<Chart> {
        let mut chart = chart();
        change(&mut chart);
        Chart::decode(&chart.encode()?)
    }

    #[test]
    fn a_chart_with_a_number_that_is_not_one_is_refused() {
        assert!(decoded_with(|_| {}).is_ok());
        let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
        for v in bad {
            let cases: Vec<(&str, Box<dyn FnOnce(&mut Chart)>)> = vec![
                ("hop", Box::new(move |c| c.curves.hop = v)),
                ("loudness", Box::new(move |c| c.curves.loudness[0] = v)),
                ("brightness", Box::new(move |c| c.curves.brightness[0] = v)),
                ("percussive", Box::new(move |c| c.curves.percussive[0] = v)),
                ("beat_conf", Box::new(move |c| c.curves.beat_conf[0] = v)),
                ("feel", Box::new(move |c| c.curves.feel[0] = v)),
                ("beat strength", Box::new(move |c| c.beats[0].strength = v)),
                (
                    "beat confidence",
                    Box::new(move |c| c.beats[0].confidence = v),
                ),
                (
                    "section energy",
                    Box::new(move |c| c.sections[0].energy = v),
                ),
                ("section rank", Box::new(move |c| c.sections[0].rank = v)),
                ("section label", Box::new(move |c| c.sections[0].label = v)),
                ("stream strength", Box::new(move |c| c.streams[0][0].1 = v)),
                ("stream time", Box::new(move |c| c.streams[0][0].0 = v)),
                ("lead start", Box::new(move |c| c.lead[0].start = v)),
                (
                    "meter confidence",
                    Box::new(move |c| c.meter_confidence = v),
                ),
            ];
            for (what, change) in cases {
                assert!(decoded_with(change).is_err(), "{what} {v}");
            }
        }
        // A hop of 0 or under with curves in the chart.
        for hop in [0.0, -0.5] {
            assert!(decoded_with(|c| c.curves.hop = hop).is_err(), "hop {hop}");
        }
        // Streams and the lead that are out of order break the searches by time.
        assert!(
            decoded_with(|c| {
                c.streams[0] = vec![(2.0, 0.5), (1.0, 0.5)];
            })
            .is_err()
        );
        assert!(
            decoded_with(|c| {
                c.lead = vec![
                    Lead {
                        start: 8.0,
                        end: 9.0,
                        stream: 0.0,
                    },
                    Lead {
                        start: 1.0,
                        end: 2.0,
                        stream: 0.0,
                    },
                ];
            })
            .is_err()
        );
        // Every beat of a chart that is not usable is refused at the same time as its curve.
        assert!(
            decoded_with(|c| c.kick_rolls = vec![KickRoll {
                start: f64::NAN,
                end: 1.0,
                k: 2,
                bpm: 100.0,
                measured_bpm: 100.0,
                strength: 0.5,
            }])
            .is_err()
        );
    }

    #[test]
    fn a_curve_with_no_usable_hop_or_time_reads_as_0() {
        let values = [0.0, 1.0, 0.5];
        assert_eq!(curve(&values, 0.5, 0.25), 0.5);
        for hop in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
            assert_eq!(curve(&values, hop, 0.25), 0.0, "hop {hop}");
        }
        for t in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(curve(&values, 0.5, t), 0.0, "t {t}");
        }
        assert_eq!(curve(&[], 0.5, 0.25), 0.0);
    }

    #[test]
    fn section_audible_tracks_section_energy_and_handles_legacy_and_empty_charts() {
        let with_p10 = |energy: f64, p10: f64| {
            let mut c = geared(&[(0.0, 20.0, energy)], &[4.0], 120.0, 4.0, 1.0, 4);
            c.loudness_p10 = p10;
            c.finish().at(10.0)
        };
        assert_eq!(with_p10(0.8, 0.5).section_audible, Some(1.0));
        assert_eq!(with_p10(0.25, 0.5).section_audible, Some(0.5));
        assert_eq!(with_p10(0.0, 0.5).section_audible, Some(0.0));
        // Legacy charts (loudness_p10 == 0.0) treat any positive energy as fully heard.
        assert_eq!(with_p10(0.4, 0.0).section_audible, Some(1.0));
        assert_eq!(with_p10(0.0, 0.0).section_audible, Some(0.0));
        // A chart without sections leaves section_audible None.
        let mut empty = geared(&[(0.0, 20.0, 0.5)], &[4.0], 120.0, 4.0, 1.0, 4);
        empty.sections.clear();
        empty.loudness_p10 = 0.5;
        assert_eq!(empty.finish().at(0.0).section_audible, None);
        assert_eq!(ChartState::default().section_audible, None);
        // A silent section with section_feel == 0.0 produces sway == 1.0 even with aud == 1.0.
        let mut silent = geared(&[(0.0, 20.0, 0.5)], &[4.0], 120.0, 4.0, 1.0, 4);
        silent.curves.feel = vec![0.0; 41];
        silent.loudness_p10 = 0.0;
        let state = silent.finish().at(10.0);
        assert_eq!(state.section_audible, Some(1.0));
        assert_eq!(state.section_feel, 0.0);
        assert_eq!(
            crate::scene::signals::section_feel_sway(
                state.section_feel,
                state.song_feel,
                state.section_audible.unwrap_or(1.0),
            ),
            1.0
        );
    }
}
