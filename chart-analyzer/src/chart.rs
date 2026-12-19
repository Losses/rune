//! The chart, the analysis's output: plain data in the shape of the Python prototype's charts,
//! so that it can be written as JSON and read by the Python tools (and read back, as the
//! visualizer's tests do).

use serde::{Deserialize, Serialize};

/// Names the Python tools know the analyzer by.
pub const ANALYZER: &str = "rune-2";
/// The wire version of a chart (the bundle's `to_chart` writes the same one).
pub const CHART_VERSION: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Chart {
    pub version: u32,
    pub title: String,
    pub audio: String,
    pub duration: f64,
    pub analysis_seconds: f64,
    /// Which analyzer made the chart (an extra field; the Python's charts have none).
    pub analyzer: String,
    pub tempo: Tempo,
    pub beats: Vec<Beat>,
    pub meter: Meter,
    /// Group accents and the time of each visual action in a complete playback analysis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_tree: Option<crate::meter_tree::MeterTimeline>,
    pub sections: Vec<Section>,
    pub streams: Streams,
    pub lead: Vec<LeadSpan>,
    pub curves: Curves,
    /// How much the song sounds like it has drums, 0 to 1: the drum weight that the analysis
    /// gives the percussive streams. 1 in a chart made before it was measured.
    #[serde(default = "full_weight")]
    pub drum_weight: f64,
    /// The song's loudness range in LU (EBU Tech 3342, over the K-weighted short-term loudness of
    /// each coarse frame); 0 in a chart made before it was measured, and for a song with no sound
    /// above -70 LUFS.
    #[serde(default)]
    pub lra: f64,
    /// For each section, how far its gated loudness is over the song's gate, in LU (EBU Tech 3341
    /// and 3342); 0 for a section with no sound over the gate. Empty in a chart made before it was
    /// measured (version 2 and under).
    #[serde(default)]
    pub section_loudness_lu: Vec<f64>,
    /// The 10th percentile of the gated short-term loudness on the scale of `curves.loudness`, 0 to
    /// 1: from there up the music counts as fully heard. 0 in a chart made before it was measured.
    #[serde(default)]
    pub loudness_p10: f64,
    /// The spans `[start, end)` (s) where the S-weighted power of the song is at or under the
    /// loudness gate (IEC 61672-1 time weighting, one second). Empty in a chart made before it was
    /// measured.
    #[serde(default)]
    pub silent_spans: Vec<[f64; 2]>,
    /// The stretches where the low-frequency hits run at a whole multiple of the beat grid (a kick
    /// roll), found beside the grid and never in it (`kick_roll.rs`). Empty for most songs, and
    /// then not written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kick_rolls: Vec<KickRoll>,
}

/// A stretch of a song where the low hits run at `k` times the beat grid's rate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KickRoll {
    pub start: f64,
    pub end: f64,
    /// The multiple of the beat: 2, 3 or 4.
    pub k: u8,
    /// `k` times the grid's tempo over the roll (hits a minute, locked to the grid).
    pub bpm: f64,
    /// The rate the autocorrelation measured (hits a minute).
    pub measured_bpm: f64,
    /// The mean autocorrelation peak of the roll's windows, 0 to 1.
    pub strength: f64,
}

fn full_weight() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Tempo {
    /// 0 when the music has no clear pulse.
    pub bpm: f64,
    pub confidence: f64,
    /// How fast the whole song sounds, Hz.
    pub feel: f64,
    /// The octave of the motion against the beat grid: the scene moves at `bpm * 2^motion_octave`.
    /// 0 in every chart the analyzer writes now: the motion follows the grid, also where the grid
    /// took the slower of two octaves. A chart made earlier may carry 1
    /// there (the motion kept the faster octave), and the visualizer still reads it.
    #[serde(default)]
    pub motion_octave: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Beat {
    pub t: f64,
    pub bar: i64,
    /// 0 is the downbeat of bar `bar`.
    pub pos: i64,
    pub strength: f64,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Meter {
    pub beats_per_bar: u32,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Section {
    pub start: f64,
    pub end: f64,
    pub label: String,
    pub energy: f64,
    pub repeat: u32,
    pub confidence: f64,
}

/// One onset stream: a name for the viewer and its events, `[t, strength]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Stream {
    pub name: String,
    pub events: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Streams {
    pub low: Stream,
    pub mid: Stream,
    pub high: Stream,
    pub harmonic: Stream,
    pub phrase: Stream,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LeadSpan {
    pub start: f64,
    pub end: f64,
    /// A key of `streams`, or none when nothing stands out.
    pub stream: Option<String>,
}

/// Curves sampled every `hop` seconds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Curves {
    pub hop: f64,
    pub loudness: Vec<f64>,
    pub brightness: Vec<f64>,
    pub percussive: Vec<f64>,
    pub beat_conf: Vec<f64>,
    pub feel: Vec<f64>,
    /// Tonal-centroid distance per second (Harte et al. 2006's harmonic change detection
    /// function), of the full mix: it peaks where the harmony changes. Empty in a chart made
    /// before it was measured.
    #[serde(default)]
    pub harmonic_change: Vec<f64>,
    /// Harmonic and mid-band events per second over a 3 s window centred on the frame. On a song
    /// with drums the mid events are drum hits too.
    #[serde(default)]
    pub note_density: Vec<f64>,
    /// How the K-weighted short-term loudness is changing, LU per second (positive in a
    /// crescendo); 0 within 1.5 s of the ends.
    #[serde(default)]
    pub swell: Vec<f64>,
    /// The drum weight at each frame, 0 to 1: the weight the analysis gives a percussive event
    /// there (the larger of the song's and the local one).
    #[serde(default)]
    pub drum_weight: Vec<f64>,
}

impl Chart {
    /// A chart with no beats and nothing else found, of a `duration` (s) long song.
    pub fn empty(duration: f64) -> Chart {
        let stream = |name: &str| Stream {
            name: name.to_string(),
            events: vec![],
        };
        Chart {
            version: CHART_VERSION,
            title: String::new(),
            audio: String::new(),
            duration,
            analysis_seconds: 0.0,
            analyzer: ANALYZER.to_string(),
            tempo: Tempo {
                bpm: 0.0,
                confidence: 0.0,
                feel: 0.0,
                motion_octave: 0,
            },
            beats: vec![],
            meter: Meter {
                beats_per_bar: 4,
                confidence: 0.0,
            },
            meter_tree: None,
            sections: vec![],
            streams: Streams {
                low: stream("low hits"),
                mid: stream("mid hits"),
                high: stream("high hits"),
                harmonic: stream("harmonic and melodic onsets"),
                phrase: stream("phrase starts"),
            },
            lead: vec![],
            curves: Curves {
                hop: crate::np::round_to(crate::front::CHOP as f64 / crate::front::SR as f64, 6),
                loudness: vec![],
                brightness: vec![],
                percussive: vec![],
                beat_conf: vec![],
                feel: vec![],
                harmonic_change: vec![],
                note_density: vec![],
                swell: vec![],
                drum_weight: vec![],
            },
            drum_weight: 1.0,
            lra: 0.0,
            section_loudness_lu: vec![],
            loudness_p10: 0.0,
            silent_spans: vec![],
            kick_rolls: vec![],
        }
    }
}
