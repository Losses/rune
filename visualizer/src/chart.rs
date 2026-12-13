//! Charts: what an analysis of the whole song found, looked up at the song time of each frame.
//!
//! A chart is what the chart analyzer (`chart_analyzer`) finds in one audio file (beats, bars,
//! sections, onset streams, the leading stream and loudness curves; every level is relative to
//! the song). The visualizer analyses the file that plays itself, in the background
//! ([`ChartFollower`]); until the chart is ready the live beat tracker drives the scenes. With a
//! chart the scenes know what is coming: the next section, the next downbeat. A streamed track
//! has no file here: its player's download of it is analysed once all of it is there
//! ([`WholeAudio`]).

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
use chart_analyzer::chart::{Beat, Curves};
use chart_analyzer::decode::Cancelled;
use chart_analyzer::meter_tree::{MeterAction, MeterState, MeterTimeline};
use fsio::FsIo;
use log::{info, warn};
use serde::{Deserialize, Serialize};

use crate::rhythm::Rhythm;
use bincode::config;
use bincode::serde as bincode_serde;

/// The streams, in the order of [`ChartState::events`]; a lead of `i + 1` is stream `i`.
const STREAMS: [&str; 5] = ["low", "mid", "high", "harmonic", "phrase"];
/// How fast an onset fades in [`ChartState::events`], per stream (seconds).
const EVENT_DECAY: [f64; 5] = [0.12, 0.12, 0.08, 0.15, 0.6];
/// The legacy feed starts with a bincode varint (beat count), whose first byte cannot be 255.
const METER_FEED: [u8; 2] = [0xff, 1];

/// A song time that differs from the shown one by more than this is a seek: jump to it.
const SEEK_THRESHOLD: f64 = 0.3;
/// Share of the gap to the reported song time closed each frame, which smooths the 100 ms
/// steps of the player's reports.
const CLOCK_PULL: f64 = 0.1;
/// The loudness (0 to 1, against the song's own range) under which the chart's music counts as
/// silent, as the analyzer's streams take it.
const SILENT_LOUDNESS: f64 = 0.05;
/// How long (seconds) the loudness must have stayed under [`SILENT_LOUDNESS`] for the song to
/// count as silent: a short gap or a staccato rest keeps the beat.
const SILENT_SPAN: f64 = 1.0;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    curves: Curves,
    song_feel: f64,
    // The versioned feed carries this alongside the original chart layout.
    #[serde(skip)]
    meter_tree: Option<MeterTimeline>,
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

/// The longest run of actions a single frame can count before it is treated as a seek.
pub(crate) const MAX_ACTIONS_PER_FRAME: usize = 8;
/// Forward jumps larger than a stepper catch-up cannot deliver action starts.
pub(crate) const ACTION_WINDOW: f64 = 1.0;

/// The chart at one moment, for the scenes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChartState {
    /// Tempo over the beats around now; 0 without beats.
    pub bpm: f64,
    /// Index and phase of the current action. Only legacy charts extrapolate between beats
    /// outside the analyzed range.
    pub beat: f64,
    pub beat_confidence: f64,
    /// Strength of the current accent group, zero outside an action; absent on legacy charts.
    pub meter_strength: Option<f64>,
    /// The actual group in this local meter, independent of the time to the next downbeat.
    pub action_pos: Option<u32>,
    /// Strengths of audible action starts, newest first, covering one slow frame.
    pub action_weights: Option<[f32; MAX_ACTIONS_PER_FRAME]>,
    /// Bit 0 is the latest action. Muted actions still advance the raw chart clock.
    pub silent_actions: u8,
    /// Which of the muted actions also started a bar.
    pub silent_downbeats: u8,
    /// Latest onsets in the frame window not covered by an audible action.
    pub independent_onsets: [LatestOnset; 5],
    /// Seconds until the last four actions of this section, counted back from its end.
    pub burst_in: [Option<f32>; 4],
    /// Bars since the first, with the phase within the bar as the fraction.
    pub bar: f64,
    pub beats_per_bar: f64,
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
    pub brightness: f64,
    pub percussive: f64,
    /// How clear the pulse is around now.
    pub pulse: f64,
    /// How fast it sounds now and over the whole song: the centroid of the modulation spectrum
    /// of the spectrum's change, about 3 Hz for a ballad to 7 for drum and bass; 0 if the chart
    /// predates it.
    pub feel: f64,
    pub song_feel: f64,
    /// Nothing has been heard for [`SILENT_SPAN`]: a song's silent end or a gap of a second or more. The chart's
    /// beats go on through it at the last tempo, but there is no beat there to follow, so
    /// scenes are told of none (see [`crate::scene::inputs::music`]).
    pub silent: bool,
}

impl ChartState {
    /// Count action starts across free passages, but not when the lab removes the pulse.
    pub(crate) fn follows_actions(&self) -> bool {
        self.meter_strength
            .is_some_and(|strength| self.bpm > 0.0 || strength == 0.0)
    }
}

impl Chart {
    /// Encode a completed analysis for the renderer feed.
    pub fn encode(&self) -> anyhow::Result<Vec<u8>> {
        match &self.meter_tree {
            Some(tree) => {
                bincode_serde::encode_to_vec((METER_FEED, self, tree), config::standard())
            }
            None => bincode_serde::encode_to_vec(self, config::standard()),
        }
        .map_err(Into::into)
    }

    /// Decode a chart supplied by the renderer feed.
    pub fn decode(bytes: &[u8]) -> anyhow::Result<Self> {
        let (chart, consumed) = if let Some(payload) = bytes.strip_prefix(&METER_FEED) {
            let ((mut chart, tree), n): ((Self, MeterTimeline), _) =
                bincode_serde::decode_from_slice(payload, config::standard())?;
            validate_meter(&tree)?;
            chart.meter_tree = Some(tree);
            (chart, n + METER_FEED.len())
        } else {
            bincode_serde::decode_from_slice::<Self, _>(bytes, config::standard())?
        };
        anyhow::ensure!(consumed == bytes.len(), "chart has trailing bytes");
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
        Ok(chart)
    }

    /// The chart of an analysis, as the scenes look it up.
    pub fn from_analysis(chart: chart_analyzer::Chart) -> Self {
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
        Self {
            beats: if chart.meter_tree.is_none() {
                chart.beats
            } else {
                Vec::new()
            },
            meter_tree: chart.meter_tree,
            beats_per_bar: f64::from(chart.meter.beats_per_bar.max(1)),
            meter_confidence: chart.meter.confidence,
            sections,
            song,
            streams,
            lead,
            curves: chart.curves,
            song_feel: chart.tempo.feel,
        }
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
    /// All measured onsets are present. Downbeats are strong beats; accents mark sections.
    pub fn events_in(&self, start: f64, end: f64, out: &mut Vec<ChartEvent>) {
        self.collect_events(start, end, false, out);
    }

    /// For scenes that map both beats and low onsets to the same motion, follow
    /// the accent groups where known. Elsewhere, retain independent low onsets.
    pub(crate) fn motion_events_in(&self, start: f64, end: f64, out: &mut Vec<ChartEvent>) {
        self.collect_events(start, end, true, out);
    }

    fn collect_events(&self, start: f64, end: f64, motion: bool, out: &mut Vec<ChartEvent>) {
        out.clear();
        if end < start {
            return;
        }
        if let Some(tree) = &self.meter_tree {
            let first = tree.actions.partition_point(|a| a.t < start);
            for action in tree.actions[first..].iter().take_while(|a| a.t <= end) {
                if motion && silent(&self.curves.loudness, self.curves.hop, action.t) {
                    continue;
                }
                out.push(ChartEvent {
                    time: action.t as f32,
                    strength: action.strength as f32,
                    kind: ChartEventKind::Beat,
                });
            }
        } else {
            let first = self.beats.partition_point(|b| b.t < start);
            for b in self.beats[first..].iter().take_while(|b| b.t <= end) {
                if motion && near(&self.streams[0], b.t, |&(time, _)| time) {
                    continue;
                }
                out.push(ChartEvent {
                    time: b.t as f32,
                    strength: b.strength.clamp(0.1, 1.0) as f32,
                    kind: ChartEventKind::Beat,
                });
            }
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
                if motion
                    && kind == ChartEventKind::Low
                    && let Some(tree) = &self.meter_tree
                    && !independent_low(tree, t)
                {
                    continue;
                }
                out.push(ChartEvent {
                    time: t as f32,
                    strength: s.clamp(0.05, 1.0) as f32,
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

    /// The song length in seconds, including any final passage without a beat.
    pub fn length(&self) -> f64 {
        if let Some(span) = self.meter_tree.as_ref().and_then(|tree| tree.spans.last()) {
            return span.t1;
        }
        let beat = self.beats.last().map_or(0.0, |b| b.t);
        self.sections.last().map_or(beat, |s| s.end)
    }

    /// The action at this absolute index, for motions spanning several groups.
    pub(crate) fn action_at(&self, index: usize) -> Option<&MeterAction> {
        self.meter_tree.as_ref()?.actions.get(index)
    }

    /// Map an action index and phase to bar time. A pickup after a meter
    /// change can have a different local group number from its index since
    /// the last downbeat. Give each actual interval in the bar equal weight.
    pub(crate) fn bar_at_beat(&self, beat: f64) -> Option<f64> {
        let actions = &self.meter_tree.as_ref()?.actions;
        if beat < 0.0 || actions.is_empty() {
            return Some(-1.0);
        }
        let i = (beat as usize).min(actions.len() - 1);
        let bar = actions[i].bar;
        let first = actions[..i].partition_point(|a| a.bar < bar);
        let end = i + 1 + actions[i + 1..].partition_point(|a| a.bar == bar);
        let phase = (beat - first as f64) / (end - first) as f64;
        // A scaled binding can run beyond the chart at the last bar's rate.
        // Even there, conversion to f32 must not round a held phase up to
        // the next bar while the song is resting.
        let next_bar = bar as f64 + phase.floor() + 1.0;
        Some((bar as f64 + phase).min(f64::from((next_bar as f32).next_down())))
    }

    /// The chart at song time `t` (seconds).
    pub fn at(&self, t: f64) -> ChartState {
        let mut state = ChartState::default();
        for (i, events) in self.streams.iter().enumerate() {
            state.events[i] = envelope(events, t, EVENT_DECAY[i]);
            state.latest[i] = latest_onset(events, t);
        }
        if let Some(tree) = &self.meter_tree {
            meter_at(tree, self, t, &mut state);
            state.bar = self.bar_at_beat(state.beat).unwrap();
        } else {
            state.beats_per_bar = self.beats_per_bar;
            state.meter_confidence = self.meter_confidence;
            self.beats_at(t, &mut state);
        }
        self.section_at(t, &mut state);
        if let Some(lead) = span_at(&self.lead, t, |l| (l.start, l.end)) {
            state.lead = lead.stream;
            if lead.stream > 0.0 {
                state.lead_event = state.events[lead.stream as usize - 1];
            }
        }
        let c = &self.curves;
        state.loudness = curve(&c.loudness, c.hop, t);
        state.silent = silent(&c.loudness, c.hop, t);
        state.brightness = curve(&c.brightness, c.hop, t);
        state.percussive = curve(&c.percussive, c.hop, t);
        state.pulse = if self.meter_tree.is_some() {
            state.beat_confidence
        } else {
            curve(&c.beat_conf, c.hop, t)
        };
        if !c.feel.is_empty() {
            state.feel = curve(&c.feel, c.hop, t);
            state.song_feel = self.song_feel;
        }
        state
    }

    fn beats_at(&self, t: f64, state: &mut ChartState) {
        let beats = &self.beats;
        if beats.len() < 2 {
            return;
        }
        // The beat at or before `t`, or the first one; the next one bounds the phase.
        let i = beats
            .partition_point(|b| b.t <= t)
            .saturating_sub(1)
            .min(beats.len() - 2);
        let (a, b) = (&beats[i], &beats[i + 1]);
        let phase = (t - a.t) / (b.t - a.t).max(1e-3);
        state.beat = i as f64 + phase;
        // Tempo over up to 8 beats around now.
        let (lo, hi) = (i.saturating_sub(4), (i + 4).min(beats.len() - 1));
        state.bpm = 60.0 * (hi - lo) as f64 / (beats[hi].t - beats[lo].t).max(1e-3);
        state.beat_confidence = a.confidence;
        state.bar = a.bar as f64 + (a.pos as f64 + phase) / self.beats_per_bar;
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
        if let Some(tree) = &self.meter_tree {
            // Section boundaries are rounded to milliseconds. An action
            // aligned with the end belongs to the next section.
            let mut until = s.end - 0.0005;
            let end = tree.actions.partition_point(|a| a.t < until);
            for (slot, a) in state
                .burst_in
                .iter_mut()
                .zip(tree.actions[..end].iter().rev())
            {
                if a.t < s.start - 0.0005 || a.end < until {
                    break;
                }
                *slot = Some((a.t - t) as f32);
                until = a.t;
            }
        }
        state.section_confidence = s.confidence;
        state.song = Some(Arc::clone(&self.song));
    }
}

/// Look across scheduling windows, but never discard a free passage's onsets
/// because of beats from a different passage.
fn independent_low(tree: &MeterTimeline, t: f64) -> bool {
    let Some(span) = span_at(&tree.spans, t, |s| (s.t0, s.t1)) else {
        return true;
    };
    match span.state {
        MeterState::Free => true,
        MeterState::Meter => false,
        MeterState::Shifting => {
            // Changing bars can contain runs of known groups and stretches
            // with only a pulse. Only the latter need proximity deduplication.
            let grouped =
                span_at(&tree.actions, t, |a| (a.t, a.end)).is_some_and(|a| a.beats_per_bar > 0);
            !grouped && !near(&tree.actions, t, |a| a.t)
        }
    }
}

fn near<T>(events: &[T], t: f64, time: impl Fn(&T) -> f64) -> bool {
    const KICK_GAP: f64 = 0.14;
    let i = events.partition_point(|e| time(e) <= t - KICK_GAP);
    events.get(i).is_some_and(|e| time(e) < t + KICK_GAP)
}

/// The feed cannot run the action clock on overlapping, unordered or unbounded intervals.
fn validate_meter(tree: &MeterTimeline) -> anyhow::Result<()> {
    // The longest phrase the analyzer admits has 42 slots.
    const MAX_ACTIONS_PER_BAR: usize = 42;
    let mut end = 0.0;
    for span in &tree.spans {
        anyhow::ensure!(
            end <= span.t0 && span.t0 < span.t1 && span.t1.is_finite(),
            "chart has an invalid meter span"
        );
        // Fixed groups use phrase-relative offsets. Each shifting bar and its
        // children use the observed downbeat pair on the span's own grid.
        let mut anchors = span.shifting.iter().flat_map(|run| run.windows(2));
        let mut bar = None;
        for group in &span.groups {
            let stop = group.offset.checked_add(group.length);
            let valid = match span.state {
                MeterState::Meter => stop.is_some_and(|n| n <= span.cycle_eighths),
                MeterState::Shifting if group.depth == 0 => {
                    bar = anchors.next();
                    bar.is_some_and(|p| group.offset == p[0] && stop == Some(p[1]))
                }
                MeterState::Shifting => {
                    bar.is_some_and(|p| p[0] <= group.offset && stop.is_some_and(|n| n <= p[1]))
                }
                MeterState::Free => false,
            };
            anyhow::ensure!(
                group.length > 0 && valid,
                "chart has an invalid meter group"
            );
        }
        anyhow::ensure!(
            anchors.next().is_none(),
            "chart has an unmatched bar anchor"
        );
        end = span.t1;
    }
    // An action can last into the next meter until its first group starts.
    // Only consecutive pulsed spans can share such an interval.
    let mut actions = tree.actions.iter().peekable();
    let mut bar = -1;
    for run in tree
        .spans
        .chunk_by(|a, b| a.state != MeterState::Free && b.state != MeterState::Free && a.t1 == b.t0)
    {
        if run[0].state == MeterState::Free {
            continue;
        }
        let mut end = run[0].t0;
        let until = run.last().unwrap().t1;
        while let Some(action) = actions.next_if(|a| a.t < until) {
            let bpm = action.bpm as f32;
            anyhow::ensure!(
                end <= action.t
                    && action.t < action.end
                    && action.end <= until
                    && action.bar >= bar
                    && action.beats_per_bar <= MAX_ACTIONS_PER_BAR
                    && action.pos < action.beats_per_bar.max(1)
                    && bpm.is_finite()
                    && bpm > 0.0
                    && (0.0..=1.0).contains(&action.confidence)
                    && (0.0..=1.0).contains(&action.strength),
                "chart has an invalid meter action"
            );
            end = action.end;
            bar = action.bar;
        }
    }
    anyhow::ensure!(
        actions.next().is_none(),
        "chart has an action outside the pulse"
    );
    Ok(())
}

/// Count only real group starts. During a rest, hold the last indices so the next
/// group advances the counters once, no matter how long the rest lasted.
fn meter_at(tree: &MeterTimeline, chart: &Chart, t: f64, state: &mut ChartState) {
    let curves = &chart.curves;
    let count = tree.actions.partition_point(|a| a.t <= t);
    state.beat = count as f64 - 1.0;
    state.meter_strength = Some(0.0);
    state.independent_onsets = state.latest;
    let Some(i) = count.checked_sub(1) else {
        return;
    };
    let action = &tree.actions[i];
    let mut weights = [1.0; MAX_ACTIONS_PER_FRAME];
    let mut audible = 0;
    // Check at each attack, just as in motion_events_in. The frame can
    // arrive on the other side of a silence boundary.
    for offset in 0..count.min(MAX_ACTIONS_PER_FRAME) {
        let j = i - offset;
        let a = &tree.actions[j];
        let overlaps = t - a.end < ACTION_WINDOW;
        if overlaps && silent(&curves.loudness, curves.hop, a.t) {
            state.silent_actions |= 1 << offset;
            if a.bar > j.checked_sub(1).map_or(-1, |k| tree.actions[k].bar) {
                state.silent_downbeats |= 1 << offset;
            }
        } else {
            weights[audible] = a.strength as f32;
            audible += 1;
            // Walk backwards past paired onsets, keeping any earlier onset
            // in a free passage even when the pulse has already resumed.
            if overlaps {
                for (i, onset) in state.independent_onsets.iter_mut().enumerate() {
                    if onset.count > 0 && (a.t..a.end).contains(&onset.time) {
                        *onset = latest_onset(&chart.streams[i], a.t.next_down());
                    }
                }
            }
        }
    }
    state.action_weights = Some(weights);
    if t >= action.end {
        state.beat = (count as f64).next_down();
        return;
    }
    let phase = (t - action.t) / (action.end - action.t);
    state.beat += phase;
    state.bpm = action.bpm;
    state.beat_confidence = action.confidence;
    state.meter_strength = Some(action.strength);
    if action.beats_per_bar > 0 {
        state.action_pos = Some(action.pos as u32);
        state.beats_per_bar = action.beats_per_bar as f64;
        state.meter_confidence = action.confidence;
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
    if values.is_empty() || hop <= 0.0 {
        return 0.0;
    }
    let x = (t / hop).max(0.0);
    let i = (x as usize).min(values.len() - 1);
    let j = (i + 1).min(values.len() - 1);
    let f = (x - i as f64).clamp(0.0, 1.0);
    values[i] * (1.0 - f) + values[j] * f
}

/// Whether the loudness curve stayed under [`SILENT_LOUDNESS`] over the last [`SILENT_SPAN`]
/// before `t`; never without a curve, as in an older chart.
fn silent(values: &[f64], hop: f64, t: f64) -> bool {
    if values.is_empty() || hop <= 0.0 {
        return false;
    }
    let last = values.len() - 1;
    let from = (((t - SILENT_SPAN) / hop).max(0.0) as usize).min(last);
    let to = ((t / hop).max(0.0).ceil() as usize).min(last);
    values[from..=to].iter().all(|&v| v < SILENT_LOUDNESS)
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
                },
                Self::LocalFile {
                    path: next_path,
                    fsio: next_fsio,
                },
            ) => {
                current_path == next_path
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
}

impl SongClock {
    /// The song time at `now`. While the music plays, within [`SEEK_THRESHOLD`] of the reported
    /// time and looked at less than that long ago, it runs at the wall clock's pace and closes
    /// [`CLOCK_PULL`] of the gap per frame. Otherwise it is the reported time: a seek or a new
    /// track, while paused (a seek then shows where it went), and on playing again after a pause,
    /// in which the clock was not looked at (it would have run on through the pause).
    pub fn tick(&mut self, playback: &Playback, now: Instant) -> f64 {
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
                    && now.saturating_duration_since(last).as_secs_f64() <= SEEK_THRESHOLD
                    && (reported - shown).abs() <= SEEK_THRESHOLD =>
            {
                let ahead = shown + now.saturating_duration_since(last).as_secs_f64();
                ahead + (reported - ahead) * CLOCK_PULL
            }
            _ => reported,
        };
        self.shown = Some(shown);
        self.last = Some(now);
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
    /// How many charts have arrived: which one `chart` is, for what is made from it.
    arrivals: u64,
    loading: Option<Receiver<Option<Chart>>>,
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
            arrivals: 0,
            loading: None,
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
            self.source = playback.source.kept();
            self.chart = None;
            self.clock.reset();
            self.cancel_analysis();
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
                self.arrivals += 1;
            } else if let ChartSource::LocalFile {
                fsio: Some(fsio),
                path,
            } = &self.source
                && !path.as_os_str().is_empty()
            {
                self.loading = Some(self.analyse(Analysis::File {
                    fsio: Arc::clone(fsio),
                    path: path.clone(),
                }));
            }
        }
        self.analyse_stream(&playback.source);
        if let ChartSource::Remote {
            item: _,
            chart: Some(chart),
        } = &playback.source
            && self.source.same_item(&playback.source)
            && self.chart.is_none()
        {
            self.chart = Some(Arc::clone(chart));
            self.arrivals += 1;
        }
        let mut arrived = false;
        if let Some(receiver) = &self.loading {
            match receiver.try_recv() {
                Ok(chart) => {
                    arrived = chart.is_some();
                    self.arrivals += u64::from(arrived);
                    self.chart = chart.map(Arc::new);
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
                Ok(chart) => {
                    info!("Analysed {name} in {:.2?}", start.elapsed());
                    Some(Chart::from_analysis(chart))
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
        if let (ChartSource::LocalFile { .. } | ChartSource::Stream { .. }, Some(chart)) =
            (&self.source, &self.chart)
        {
            *self.kept.lock().unwrap_or_else(PoisonError::into_inner) =
                Some((self.source.kept(), Arc::clone(chart)));
        }
    }
}

/// What an analysis reads: a file, or the whole audio of a stream.
enum Analysis {
    File {
        fsio: Arc<FsIo>,
        path: PathBuf,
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

    fn run(self, cancel: &AtomicBool) -> anyhow::Result<chart_analyzer::Chart> {
        match self {
            Self::File { fsio, path } => chart_analyzer::analyze_file(&fsio, &path, cancel),
            Self::Source {
                reader,
                extension,
                name,
            } => chart_analyzer::analyze_source(reader, extension.as_deref(), &name, cancel),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::process as std_process;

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

    #[test]
    fn beats_and_bars_follow_the_legacy_feed() {
        let bytes = bincode_serde::encode_to_vec(chart(), config::standard()).unwrap();
        let legacy = Chart::decode(&bytes).unwrap();
        let s = legacy.at(1.75);
        assert_eq!(s.meter_strength, None);
        assert!((s.beat - 1.5).abs() < 1e-9);
        assert!((s.bar - 1.5 / 4.0).abs() < 1e-9);
        assert!((s.bpm - 120.0).abs() < 1e-9);
        assert_eq!(s.beat_confidence, 0.8);
        // The downbeat of bar 1 is a whole bar.
        assert!((legacy.at(3.0).bar - 1.0).abs() < 1e-9);
        // Before the first beat the grid is extrapolated.
        assert!((legacy.at(0.5).beat + 1.0).abs() < 1e-9);
        let mut events = Vec::new();
        legacy.motion_events_in(1.0, 1.0, &mut events);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, ChartEventKind::Low);
    }

    #[test]
    fn renderer_feed_keeps_group_timing_and_does_not_bridge_free_passages() {
        use chart_analyzer::meter_tree::{MeterAction, MeterSpan};

        let mut analysis: chart_analyzer::Chart = serde_json::from_str(CHART).unwrap();
        // Off-group drum hits, a coincident attack, and one just inside the free passage.
        analysis.streams.low.events = vec![[0.25, 0.8], [1.0, 1.0], [1.25, 0.6], [1.875, 0.8]];
        analysis.curves.loudness.fill(1.0);
        analysis.meter_tree = Some(MeterTimeline {
            spans: vec![
                MeterSpan {
                    t1: 1.8,
                    state: MeterState::Meter,
                    tree: "7/8[2+2+3]".into(),
                    cycle_eighths: 7,
                    fundamental_eighths: 7,
                    slots_per_beat: 2,
                    ..Default::default()
                },
                MeterSpan {
                    t0: 1.8,
                    t1: 20.0,
                    ..Default::default()
                },
            ],
            actions: [0.0, 0.5, 1.0, 1.75, 1.8]
                .windows(2)
                .enumerate()
                .map(|(i, times)| MeterAction {
                    t: times[0],
                    end: times[1],
                    bar: (i / 3) as i64,
                    pos: i % 3,
                    beats_per_bar: 3,
                    strength: if i % 3 == 0 { 1.0 } else { 0.6 },
                    confidence: 0.9,
                    bpm: 180.0 / 1.75,
                })
                .collect(),
        });
        let mut source = Chart::from_analysis(analysis);
        let mut bytes = source.encode().unwrap();
        let chart = Chart::decode(&bytes).unwrap();
        assert_eq!(chart.meter_tree, source.meter_tree);
        let state = chart.at(1.375);
        assert_eq!(
            (state.beat, state.beats_per_bar, state.bar),
            (2.5, 3.0, 2.5 / 3.0)
        );
        assert_eq!(state.meter_strength, Some(0.6));
        assert_eq!(state.bpm, chart.at(0.25).bpm);
        assert_eq!(chart.at(1.8).bpm, 0.0);
        assert_eq!(chart.at(3.0).meter_strength, Some(0.0));

        let mut events = Vec::new();
        chart.events_in(0.0, 3.0, &mut events);
        let lows: Vec<_> = events
            .iter()
            .filter(|e| e.kind == ChartEventKind::Low)
            .map(|e| e.time)
            .collect();
        assert_eq!(lows, [0.25, 1.0, 1.25, 1.875]);
        chart.motion_events_in(0.0, 3.0, &mut events);
        let times = |kind| {
            events
                .iter()
                .filter(|e| e.kind == kind)
                .map(|e| e.time)
                .collect::<Vec<_>>()
        };
        assert_eq!(times(ChartEventKind::Beat), [0.0, 0.5, 1.0, 1.75]);
        // The second downbeat does not start a new section.
        assert_eq!(times(ChartEventKind::Accent), [0.0]);
        assert_eq!(times(ChartEventKind::Low), [1.875]);
        chart.motion_events_in(1.8, 3.0, &mut events);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].time, 1.875);

        source.curves.loudness.fill(0.0);
        source.events_in(0.5, 0.5, &mut events);
        assert_eq!(events[0].kind, ChartEventKind::Beat);
        source.motion_events_in(0.5, 0.5, &mut events);
        assert!(events.is_empty());

        bytes.push(0);
        assert!(Chart::decode(&bytes).is_err());
        source.meter_tree.as_mut().unwrap().actions[3].end = 2.0;
        assert!(Chart::decode(&source.encode().unwrap()).is_err());
    }

    #[test]
    fn meter_feed_follows_observed_bars_across_a_change_of_meter() {
        use chart_analyzer::meter_tree::{MeterAction, MeterGroup, MeterSpan};

        let action = MeterAction {
            t: 0.5,
            end: 1.25,
            bar: 0,
            pos: 1,
            beats_per_bar: 2,
            strength: 0.7,
            confidence: 0.9,
            bpm: 96.0,
        };
        let mut chart = chart();
        chart.meter_tree = Some(MeterTimeline {
            spans: vec![
                MeterSpan {
                    t1: 1.0,
                    state: MeterState::Meter,
                    ..Default::default()
                },
                MeterSpan {
                    t0: 1.0,
                    t1: 2.5,
                    state: MeterState::Shifting,
                    shifting: vec![vec![1, 6]],
                    groups: vec![
                        MeterGroup {
                            offset: 1,
                            length: 5,
                            depth: 0,
                        },
                        MeterGroup {
                            offset: 1,
                            length: 3,
                            depth: 1,
                        },
                        MeterGroup {
                            offset: 4,
                            length: 2,
                            depth: 1,
                        },
                    ],
                    ..Default::default()
                },
            ],
            actions: vec![
                action,
                MeterAction {
                    t: 1.25,
                    end: 2.0,
                    bar: 1,
                    pos: 0,
                    ..action
                },
            ],
        });
        let roundtrip = |chart: &Chart| Chart::decode(&chart.encode().unwrap());
        // The first section extends past the pulse. Even its last two
        // actions are too early to count towards a burst at the boundary.
        assert_eq!(chart.at(1.125).burst_in, [None; 4]);
        chart.sections[0].end = 2.0;
        chart.sections[1].start = 2.0;
        let received = roundtrip(&chart).unwrap();
        assert_eq!(received.at(1.125).meter_strength, Some(0.7));
        assert_eq!(
            received.at(1.125).burst_in,
            [Some(0.125), Some(-0.625), None, None]
        );
        assert_eq!(received.at(1.25).bar, 1.0);
        chart.meter_tree.as_mut().unwrap().actions[0].end = 1.0;
        assert_eq!(chart.at(1.125).burst_in, [Some(0.125), None, None, None]);
        chart.meter_tree.as_mut().unwrap().actions[0].beats_per_bar = usize::MAX;
        assert!(roundtrip(&chart).is_err());
        chart.meter_tree.as_mut().unwrap().actions[0] = MeterAction {
            bpm: f64::MAX,
            ..action
        };
        assert!(roundtrip(&chart).is_err());
        let tree = chart.meter_tree.as_mut().unwrap();
        tree.actions[0] = action;
        tree.spans[1].groups[2].length += 1;
        assert!(roundtrip(&chart).is_err());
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
    fn a_second_without_sound_is_silent() {
        let curve = [0.8, 0.3, 0.04, 0.0, 0.0, 0.01, 0.0, 0.9];
        let at = |t| silent(&curve, 0.25, t);
        // The sound fades out at 0.5 s: silent once the last second holds nothing but silence.
        assert!(!at(0.5));
        assert!(!at(1.4));
        assert!(at(1.5));
        // The sound comes back at 1.75 s, and counts from the sample before it.
        assert!(!at(1.6));
        assert!(!at(9.0));
        assert!(!silent(&[], 0.25, 1.0));
        // Before the song's first sound there is no beat to follow either.
        assert!(chart().at(0.0).silent);
        assert!(!chart().at(0.5).silent);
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
        // Equal clicks establish a pulse but do not identify a downbeat.
        assert!((state.bpm - 120.0).abs() < 1.0, "{}", state.bpm);
        assert!(state.beat > 5.0);
        assert_eq!(state.beats_per_bar, 0.0);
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
        };
        assert!(follower.tick(&without_source, Instant::now()).is_none());
        assert!(follower.loading.is_none());
        let mut follower = ChartFollower::new(KeptChart::default());
        let online = Playback {
            source: ChartSource::LocalFile {
                path: PathBuf::new(),
                fsio: Some(Arc::new(FsIo::new())),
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
        follower.chart = Some(Arc::new(chart()));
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
        follower.chart = Some(Arc::new(chart()));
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
        follower.chart = Some(Arc::clone(&expected));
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
}
