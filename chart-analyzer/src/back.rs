//! The back end, a port of the Python prototype's `back()`: the decisions over a whole
//! song, taken from `front`'s curves. First the rhythm: the onset strengths, the tempo, the
//! beats and the meter with the downbeats (`rhythm`, which keeps what the rest needs in
//! `Rhythm`). Then the sections and phrase starts (`sections`), the event streams' peaks and the
//! lead (`streams`), and the curves.
//!
//! Where the Python's arrays are `float32` the values here are `f32`s held in `f64`s and the
//! arithmetic that matters for the numbers it writes is done in `f32`, see each function.

use crate::bundle::{self, AnalysisBundle};
use crate::chart::{Beat, Chart, Curves, Meter, Tempo as ChartTempo};
use crate::diag::{Diagnostics, diagnostics};
use crate::drum::{Streams, drum_weight, fused_drum_weight, relabel, song_measure};
use crate::front::{CFPS, CHOP, EPS, EPS32, FPS, Front, SR};
use crate::loudness::SongLoudness;
use crate::ndimage::{gaussian_filter1d, uniform_filter1d};
use crate::np::{floor_div, interp, mean, median, modulo, percentile, round_to, searchsorted, std};
use crate::params::Params;
use crate::prior::{SanitizedPrior, SemanticPrior};
use crate::sections::{SectionInput, feature_stack, phrase_starts, sections};
use crate::streams::{lead_stream, pick};
use crate::tempo::{OctaveEvidence, dp_beats, feel, near_max, tempo_diag_with_prior, tempo_window};
use std::cmp::Ordering;

/// How many fine and coarse frames of a front-end result lie wholly inside the first `samples`
/// samples (all of them for the whole song), so that no frame has heard past the cut. Returns
/// the samples, the fine frames and the coarse frames.
pub fn cut(f: &Front, samples: Option<usize>) -> (usize, usize, usize) {
    match samples {
        Some(s) if s < f.samples => {
            let frames = |n: usize, hop: usize| {
                (floor_div(s as i64 - (n / 2) as i64, hop as i64) + 1).max(0) as usize
            };
            (
                s,
                frames(crate::front::N, crate::front::HOP),
                frames(crate::front::CN, crate::front::CHOP),
            )
        }
        _ => (f.samples, f.flux.len(), f.loud.len()),
    }
}

/// `scale01(x, q)` of `f32` values (held in `f64`s): `x` divided by its q-th percentile, so a
/// song's strong onsets read about 1. The division is in `f32`, as numpy does it with a
/// `float32` array and a `float64` scalar.
pub fn scale01(x: &[f64], q: f64) -> Vec<f64> {
    let reference = if x.iter().any(|&v| v > 0.0) {
        percentile(x, q)
    } else {
        1.0
    };
    let divisor = (reference + EPS) as f32;
    x.iter().map(|&v| f64::from(v as f32 / divisor)).collect()
}

/// The onset streams, each scaled to its own song.
pub struct Odfs {
    pub low: Vec<f64>,
    pub mid: Vec<f64>,
    pub high: Vec<f64>,
    pub harmonic: Vec<f64>,
}

/// The onset streams of the first `nf` frames: low, mid, high percussive and harmonic note
/// onsets, smoothed (a `float32` result), scaled to the song and capped.
pub fn odf_streams(f: &Front, nf: usize, params: &Params) -> Odfs {
    Odfs {
        low: stream_odf(&f.raw_low[..nf], params),
        mid: stream_odf(&f.raw_mid[..nf], params),
        high: stream_odf(&f.raw_high[..nf], params),
        harmonic: stream_odf(&f.raw_harmonic[..nf], params),
    }
}

/// One onset stream's curve from a raw onset curve: smoothed (a `float32` result), scaled to the
/// song and capped. The diagnostics make the candidate onset functions' events through it too.
pub fn stream_odf(raw: &[f64], params: &Params) -> Vec<f64> {
    let smooth: Vec<f64> = gaussian_filter1d(raw, params.odf_sigma)
        .iter()
        .map(|&v| f64::from(v as f32))
        .collect();
    scale01(&smooth, params.scale_percentile)
        .into_iter()
        .map(|v| v.min(params.odf_ceiling))
        .collect()
}

/// The median of the smoothed onset curve over the voiced frames where it is over 0: the unit a
/// stream is measured in. `None` when there is no such frame (the stream then has no events).
pub fn voiced_median(smooth: &[f64], voiced: &[bool]) -> Option<f64> {
    let on: Vec<f64> = smooth
        .iter()
        .zip(voiced)
        .filter(|&(&v, &on)| on && v > 0.0)
        .map(|(&v, _)| v)
        .collect();
    (!on.is_empty()).then(|| median(&on))
}

/// One onset stream's curve in units of its own voiced median (see [`voiced_median`]): smoothed
/// (a `float32` result) and divided in `f32`. All 0 where the stream has no voiced onset.
pub fn stream_odf_scaled(raw: &[f64], voiced: &[bool], sigma: f64) -> Vec<f64> {
    let smooth: Vec<f64> = gaussian_filter1d(raw, sigma)
        .iter()
        .map(|&v| f64::from(v as f32))
        .collect();
    match voiced_median(&smooth, voiced) {
        Some(m) => {
            let m = m as f32;
            smooth.iter().map(|&v| f64::from(v as f32 / m)).collect()
        }
        None => vec![0.0; raw.len()],
    }
}

/// The onset strength for the beat: the whole-spectrum bands, each against its local level,
/// then the square root of their sum, in units of its standard deviation.
pub fn onset_strength_with(f: &Front, nf: usize, params: &Params) -> Vec<f64> {
    let size = (params.local_seconds * FPS) as usize;
    let mut sum = vec![0.0; nf];
    for band in [&f.band_low, &f.band_mid, &f.band_high] {
        let band = &band[..nf];
        let local = uniform_filter1d(band, size);
        let floor = params.local_floor * mean(band) + EPS;
        for ((s, b), l) in sum.iter_mut().zip(band).zip(&local) {
            *s += b / l.max(floor);
        }
    }
    let odf: Vec<f64> = sum.iter().map(|v| v.sqrt()).collect();
    let s = std(&odf) + EPS;
    odf.iter().map(|v| v / s).collect()
}

/// The onset strength as `2527a29d3` made it: a forward to the frozen [`crate::compat_v1`] one,
/// so [`onset_strength_with`] may follow [`Params::default`] without moving this wrapper.
pub fn onset_strength(f: &Front, nf: usize) -> Vec<f64> {
    crate::compat_v1::onset_strength(f, nf)
}

/// What the rhythm half of `back()` finds, and 1b's sections, lead and curves need.
pub struct Rhythm {
    pub odfs: Odfs,
    /// The song's drum weight, 0 to 1 (see `drum`): the one the streams are relabelled with and
    /// the chart carries. With a semantic prior it may be lower than `drum_weight_octave`.
    pub drum_weight: f64,
    /// The song's drum weight from the signal alone: the one the slow candidate reads, so
    /// that a prior never halves the tempo of a song with drums in it.
    pub drum_weight_octave: f64,
    /// The song's measure (see `drum::song_measure`), 0 with no events.
    pub song_measure: f64,
    /// The events of the stream the drum measure read (`Params::drum_stream`: low or mid), as
    /// picked: the chart's events of that stream.
    pub measured: Vec<[f64; 2]>,
    /// The onset strength for the beat.
    pub odf: Vec<f64>,
    pub song_feel: f64,
    /// How fast the song sounds in each window and the windows' centres (s).
    pub feels: Vec<f64>,
    pub fcenters: Vec<f64>,
    /// Per fine frame, the beat period following the tempo through the song.
    pub period: Vec<f64>,
    /// The tempo windows' centres (s) and how clear the pulse is in each, 0 to 1.
    pub ccenters: Vec<f64>,
    pub conf_w: Vec<f64>,
    /// The pulse clarity of those windows (before it is read as a confidence).
    pub clarity_w: Vec<f64>,
    /// The song's pulse, 0 to 1.
    pub song_pulse: f64,
    pub tempo: ChartTempo,
    /// Beat times (s), empty when the pulse is too weak.
    pub beats_t: Vec<f64>,
    /// The coarse frames' loudness curve, 0 to 1, and their times.
    pub loud01: Vec<f64>,
    /// The song's loudness: its gate, the frames above it and the silent spans.
    pub loudness: SongLoudness,
    /// Precomputed short-term loudness curve (LUFS) reused by swell, LRA and gating.
    pub short_term: Vec<f64>,
    /// Precomputed momentary loudness curve (LUFS) reused by section loudness and gating.
    pub momentary: Vec<f64>,
    pub ctimes: Vec<f64>,
    pub meter: Meter,
    pub beats: Vec<Beat>,
    /// What decided the tempo's octave; `None` for a song too short for a tempo.
    pub octave: Option<OctaveEvidence>,
    /// The meter search's result (`Params::enable_odd_meter`, see `meter`): when it is there, `beats`,
    /// `beats_t`, `meter` and `tempo.bpm` above are its own.
    pub(crate) odd: Option<crate::meter::Plan>,
}

/// The loudness curve of the first `nc` coarse frames, 0 to 1 against the song's own range. A
/// `float32` curve: the Python's `float32` loudness minus and over `float64` scalars stays
/// `float32`, the scalars cast to it.
fn loudness01(loud: &[f64], params: &Params) -> Vec<f64> {
    let top = percentile(loud, params.loud_top_percentile);
    let floor_db = percentile(loud, params.loud_floor_percentile).max(top - params.loud_range_db);
    let (floor, range) = (floor_db as f32, (top - floor_db + EPS) as f32);
    loud.iter()
        .map(|&l| f64::from(((l as f32 - floor) / range).clamp(0.0, 1.0)))
        .collect()
}

/// The sound of each coarse frame as 1 or 0, for the readers of "is there sound here".
fn voiced01(loudness: &SongLoudness) -> Vec<f64> {
    loudness
        .voiced
        .iter()
        .map(|&v| f64::from(u8::from(v)))
        .collect()
}

/// Which fine frames have sound: the coarse frame each lies in is over the Tech 3342 gate
/// (`loudness.voiced`). The frames past the last coarse frame take its value.
pub fn voiced_fine(loudness: &SongLoudness, nf: usize) -> Vec<bool> {
    (0..nf)
        .map(|t| {
            let c = ((t as f64 / FPS * CFPS) as usize).min(loudness.voiced.len().saturating_sub(1));
            loudness.voiced.get(c).copied().unwrap_or(false)
        })
        .collect()
}

/// The beats (frame numbers) of the song: found by DP from the onset strength steered by kick
/// and snare, with the skipped beats put back and the beats moved if the half-beat points carry
/// more kick and snare.
pub fn find_beats(odf: &[f64], km: &[f64], period: &[f64], params: &Params) -> Vec<usize> {
    let mut b = dp_beats(&period_steered(odf, km), period, params.beat_tightness);
    // Where kick and snare fall on every other beat the path may step two beats at a time: put
    // the missing beats back, never slower than the tempo found above.
    if b.len() > 2 {
        // A step of over `skipped_beat` periods (1.5: the edge between one beat and two) has a
        // beat missing in its middle; the test is `skipped_midpoints`, shared with the meter
        // search (`meter.rs`), and stays the float expression `gap > skipped_beat * period`.
        let mut with: Vec<usize> = b.clone();
        with.extend(skipped_midpoints(&b, period, params.skipped_beat));
        with.sort_unstable();
        b = with;
    }
    // Where the half-beat points carry more kick and snare than the beats around them (16
    // beats either way), the beats there are off by half.
    let mids: Vec<usize> = b.windows(2).map(|w| (w[0] + w[1]) / 2).collect();
    if mids.len() > params.half_beat_span / 2 {
        let before = &b[..b.len() - 1];
        let on = uniform_filter1d(
            &near_max(km, before, params.near_frames),
            params.half_beat_span,
        );
        let off = uniform_filter1d(
            &near_max(km, &mids, params.near_frames),
            params.half_beat_span,
        );
        b = (0..mids.len())
            .map(|i| if off[i] > on[i] { mids[i] } else { before[i] })
            .collect();
    }
    b
}

/// The onset strength with kick and snare added: they sit on the beat more than hats do, so
/// they also steer where the beats go.
pub(crate) fn period_steered(odf: &[f64], km: &[f64]) -> Vec<f64> {
    let s = std(km) + EPS;
    odf.iter().zip(km).map(|(o, k)| o + k / s).collect()
}

/// The tempo in bpm from the beats' spacing over `bpm_span` beats, `fallback` when there are
/// too few beats.
fn bpm_from_beats(beats_t: &[f64], fallback: f64, bpm_span: usize) -> f64 {
    let span = bpm_span.min(beats_t.len().saturating_sub(1));
    if span == 0 {
        return fallback;
    }
    let ibi: Vec<f64> = (span..beats_t.len())
        .map(|i| (beats_t[i] - beats_t[i - span]) / span as f64)
        .collect();
    60.0 / median(&ibi)
}

/// The four z-scored features of the beats the downbeat phase is scored with, one column per
/// feature, one row per beat of `r.beats_t` (harmonic change, kick, snare and loudness rise). The
/// beats must not be empty.
pub fn beat_features(f: &Front, nc: usize, r: &Rhythm, params: &Params) -> Vec<Vec<f64>> {
    let beats_t = &r.beats_t;
    let ctimes = &r.ctimes;
    let bi: Vec<usize> = beats_t
        .iter()
        .map(|&t| searchsorted(ctimes, t).min(ctimes.len() - 1))
        .collect();
    let chroma = &f.chroma[..nc];
    let mut bchroma: Vec<[f64; 12]> = Vec::with_capacity(bi.len());
    for (i, &a) in bi.iter().enumerate() {
        let c = bi.get(i + 1).copied().unwrap_or(ctimes.len());
        let frames = &chroma[a..c.max(a + 1)];
        let mut v = [0.0; 12];
        for fr in frames {
            v.iter_mut().zip(fr).for_each(|(x, y)| *x += y);
        }
        v.iter_mut().for_each(|x| *x /= frames.len() as f64);
        let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt() + EPS;
        bchroma.push(v.map(|x| x / norm));
    }
    let n = bi.len();
    let change: Vec<f64> = (0..n)
        .map(|i| {
            if i == 0 {
                0.0
            } else {
                1.0 - bchroma[i]
                    .iter()
                    .zip(&bchroma[i - 1])
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
            }
        })
        .collect();
    let fi: Vec<usize> = beats_t.iter().map(|&t| (t * FPS) as usize).collect();
    let kick = near_max(&r.odfs.low, &fi, params.near_frames);
    let snare = near_max(&r.odfs.mid, &fi, params.near_frames);
    let bl: Vec<f64> = bi.iter().map(|&i| r.loud01[i]).collect();
    let rise: Vec<f64> = (0..n)
        .map(|i| {
            if i == 0 {
                0.0
            } else {
                (bl[i] - bl[i - 1]).max(0.0)
            }
        })
        .collect();
    zscore_columns(&[change, kick, snare, rise])
}

/// Meter and downbeat phase from kick strength and harmonic change per beat, and the beats with
/// their bar, position, strength and confidence.
pub fn meter_and_downbeats(
    f: &Front,
    nc: usize,
    r: &Rhythm,
    params: &Params,
) -> (Meter, Vec<Beat>) {
    let none = (
        Meter {
            beats_per_bar: 4,
            confidence: 0.0,
        },
        vec![],
    );
    let beats_t = &r.beats_t;
    if beats_t.len() <= params.meter_min_beats {
        return none;
    }
    let feats = beat_features(f, nc, r, params);
    let n = beats_t.len();
    let mut results: Vec<(f64, usize, usize)> = vec![];
    for &(m, prior) in &params.meters {
        for p in 0..m {
            let mut score = 0.0;
            for (c, col) in feats.iter().enumerate() {
                let on: Vec<f64> = (0..n).filter(|i| i % m == p).map(|i| col[i]).collect();
                let off: Vec<f64> = (0..n).filter(|i| i % m != p).map(|i| col[i]).collect();
                score += (mean(&on) - mean(&off)) * params.downbeat_weights[c];
            }
            results.push((score * prior, m, p));
        }
    }
    // Sorted from the best, ties by the larger meter and phase, as sorting the tuples does.
    results.sort_by(|a, b| b.partial_cmp(a).unwrap_or(Ordering::Equal));
    let (s, m, p) = results[0];
    // The confidence is the lead of the best (meter, phase) over the next one, in units of
    // `meter_margin`, clamped to 0..1.
    let next = results.iter().skip(1).find(|r| (r.1, r.2) != (m, p));
    let rival = next.map_or(s, |r| r.0);
    let meter = Meter {
        beats_per_bar: m as u32,
        confidence: round_to(((s - rival) / params.meter_margin).clamp(0.0, 1.0), 2),
    };
    let beats = beats_t
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            let shifted = i as i64 - p as i64;
            Beat {
                t: round_to(t, 3),
                bar: floor_div(shifted, m as i64),
                pos: modulo(shifted, m as i64),
                strength: round_to(beat_strength(r.odf[(t * FPS) as usize], params), 2),
                confidence: round_to(interp(t, &r.ccenters, &r.conf_w), 2),
            }
        })
        .collect();
    (meter, beats)
}

/// A beat's strength: the probability that sound lies within 50 ms of it, from the onset strength
/// at the beat (the logistic of its log, fitted by maximum likelihood), 0 where there is none.
pub fn beat_strength(odf: f64, params: &Params) -> f64 {
    if odf.is_nan() || odf <= 0.0 {
        return 0.0;
    }
    1.0 / (1.0 + (-params.strength_slope * (odf / params.strength_full).ln()).exp())
}

/// `zscore(X)` per column: the column minus its mean over its standard deviation.
fn zscore_columns(cols: &[Vec<f64>]) -> Vec<Vec<f64>> {
    cols.iter()
        .map(|c| {
            let (m, s) = (mean(c), std(c) + EPS);
            c.iter().map(|v| (v - m) / s).collect()
        })
        .collect()
}

/// The rhythm half of `back()`: onset strengths, tempo, beats, meter and downbeats of the first
/// `nf` fine and `nc` coarse frames.
pub fn rhythm(f: &Front, nf: usize, nc: usize, params: &Params) -> Rhythm {
    rhythm_with_beat_odf(f, nf, nc, params, None)
}

/// [`rhythm`], with `beat_odf` (when given) in place of the onset strength for finding the
/// beats only: the tempo, its octave and the period the beats follow are still those of the onset
/// strength. For the diagnostics' simulation of a committee's choice; `None` is `rhythm`.
pub fn rhythm_with_beat_odf(
    f: &Front,
    nf: usize,
    nc: usize,
    params: &Params,
    beat_odf: Option<&[f64]>,
) -> Rhythm {
    rhythm_with_prior(f, nf, nc, params, beat_odf, None)
}

/// [`rhythm_with_beat_odf`] with the semantic prior `sem` (already sanitized, and `None` when
/// nothing in it is read: see `prior::effective`).
pub fn rhythm_with_prior(
    f: &Front,
    nf: usize,
    nc: usize,
    params: &Params,
    beat_odf: Option<&[f64]>,
    sem: Option<&SanitizedPrior>,
) -> Rhythm {
    let odfs = odf_streams(f, nf, params);
    // The measure reads the events of one percussive stream as they are picked, before the drum
    // weight is applied to them.
    let stream = params.drum_stream.min(1);
    let measured = [&odfs.low, &odfs.mid][stream];
    let gap = params.pick_gaps[stream];
    // A prefix without a frame has no measure: its chart is the empty one, with the default weight.
    let events = if nf == 0 {
        vec![]
    } else {
        pick(measured, gap, params)
    };
    let m_song = if nf == 0 {
        0.0
    } else {
        song_measure(f, nf, &events, gap)
    };
    // The octave stage reads the signal's weight; the relabel and the chart the fused one.
    let (w_song, w_relabel) = if nf == 0 {
        (1.0, 1.0)
    } else {
        (
            drum_weight(m_song, params),
            fused_drum_weight(m_song, sem, params),
        )
    };
    let (short_term, momentary) = crate::loudness::short_term_and_momentary(&f.k_power[..nc]);
    let loudness = crate::loudness::song_loudness_from_curves(
        &f.k_power[..nc],
        &short_term,
        &momentary,
        -crate::loudness::LRA_RELATIVE_GATE_LU,
    );
    let odf = onset_strength_with(f, nf, params);
    let ctimes: Vec<f64> = (0..nc).map(|i| i as f64 / CFPS).collect();
    let mut r = Rhythm {
        odfs,
        drum_weight: w_relabel,
        drum_weight_octave: w_song,
        song_measure: m_song,
        measured: events,
        odf,
        song_feel: 0.0,
        feels: vec![],
        fcenters: vec![],
        period: vec![],
        ccenters: vec![],
        conf_w: vec![],
        clarity_w: vec![],
        song_pulse: 0.0,
        tempo: ChartTempo {
            bpm: 0.0,
            confidence: 0.0,
            feel: 0.0,
            motion_octave: 0,
        },
        beats_t: vec![],
        loud01: loudness01(&f.loud[..nc], params),
        loudness,
        short_term,
        momentary,
        ctimes,
        meter: Meter {
            beats_per_bar: 4,
            confidence: 0.0,
        },
        beats: vec![],
        octave: None,
        odd: None,
    };
    // How fast it sounds is a curve of its own, so it is there for a song too short for a tempo.
    let fl = feel(&f.flux[..nf], params);
    if nf < tempo_window(params) {
        r.feels = fl.values;
        r.fcenters = fl.centers;
        return r;
    }
    let act_sum: f64 = fl.act.iter().sum();
    r.song_feel = fl
        .values
        .iter()
        .zip(&fl.act)
        .map(|(v, a)| v * a)
        .sum::<f64>()
        / (act_sum + EPS);
    r.feels = fl.values;
    r.fcenters = fl.centers;
    let (t, octave) = tempo_diag_with_prior(&r.odf, r.song_feel, w_song, sem, params);
    r.octave = Some(octave);
    let slow_periods = t.slow_periods.clone();
    let slow_clarity = t.slow_clarity.clone();
    let periods: Vec<f64> = t.periods.iter().map(|&p| p as f64).collect();
    // The beat period at every frame, following the tempo through the song.
    r.period = (0..nf)
        .map(|i| interp(i as f64 / FPS, &t.centers, &periods))
        .collect();
    let bpm0 = 60.0 * FPS / median(&periods);
    r.conf_w = pulse_confidence(&t.clarity, params);
    r.clarity_w = t.clarity.clone();
    r.ccenters = t.centers;
    r.song_pulse = percentile(&r.conf_w, params.pulse_percentile);
    r.tempo = ChartTempo {
        bpm: 0.0,
        confidence: round_to(r.song_pulse, 2),
        feel: round_to(r.song_feel, 2),
        motion_octave: 0,
    };
    let mut slow_by_parity = false;
    if r.song_pulse >= params.min_pulse {
        let km: Vec<f64> = r
            .odfs
            .low
            .iter()
            .zip(&r.odfs.mid)
            .map(|(a, b)| a + b)
            .collect();
        let b = find_beats(beat_odf.unwrap_or(&r.odf), &km, &r.period, params);
        r.beats_t = b.iter().map(|&i| i as f64 / FPS).collect();
        r.tempo.bpm = round_to(bpm_from_beats(&r.beats_t, bpm0, params.bpm_span), 2);
        // The fast grid may be the eighth notes of a slower beat: the beats then alternate in
        // strength. Measured only where the slow octave scores that well (a few songs).
        slow_by_parity = r
            .octave
            .as_ref()
            .is_some_and(|o| crate::tempo::slow_parity_candidate(o, params))
            && km_parity(&b, &km, params) >= params.slow_parity_ratio;
    }
    let (meter, beats) = meter_and_downbeats(f, nc, &r, params);
    r.meter = meter;
    r.beats = beats;
    // The slow grid: where the fast grid has a pulse (it found beats) and the slow octave is
    // a candidate, the grid, its beats and its meter are made again at the slow octave; it is kept
    // only when its meter is at least as sure as the fast grid's. The motion follows the slow grid, so
    // `motion_octave` stays 0 and the scene's `tempo` is the slow grid's bpm.
    let slow_asked = slow_by_parity
        || r.octave
            .as_ref()
            .is_some_and(|o| crate::tempo::slow_candidate(o, w_song));
    if let (Some(slow), true) = (&slow_periods, r.tempo.bpm > 0.0)
        && slow_asked
    {
        let slow_f: Vec<f64> = slow.iter().map(|&p| p as f64).collect();
        let period: Vec<f64> = (0..nf)
            .map(|i| interp(i as f64 / FPS, &r.ccenters, &slow_f))
            .collect();
        let km: Vec<f64> = r
            .odfs
            .low
            .iter()
            .zip(&r.odfs.mid)
            .map(|(a, b)| a + b)
            .collect();
        let b = find_beats(beat_odf.unwrap_or(&r.odf), &km, &period, params);
        let fast_beats_t =
            std::mem::replace(&mut r.beats_t, b.iter().map(|&i| i as f64 / FPS).collect());
        // The confidence describes the grid that ships: the same functions, on the slow path.
        let slow_conf = pulse_confidence(slow_clarity.as_deref().unwrap_or_default(), params);
        let slow_pulse = percentile(&slow_conf, params.pulse_percentile);
        let fast_conf = std::mem::replace(&mut r.conf_w, slow_conf);
        let fast_clarity =
            std::mem::replace(&mut r.clarity_w, slow_clarity.clone().unwrap_or_default());
        let (meter, beats) = meter_and_downbeats(f, nc, &r, params);
        if keeps_slow_grid(
            meter.confidence,
            r.meter.confidence,
            slow_pulse,
            params.min_pulse,
        ) {
            r.period = period;
            r.tempo.bpm = round_to(
                bpm_from_beats(&r.beats_t, 60.0 * FPS / median(&slow_f), params.bpm_span),
                2,
            );
            r.tempo.motion_octave = 0;
            r.song_pulse = slow_pulse;
            r.tempo.confidence = round_to(r.song_pulse, 2);
            r.meter = meter;
            r.beats = beats;
            if let Some(o) = r.octave.as_mut() {
                o.slow_taken = true;
            }
        } else {
            r.beats_t = fast_beats_t;
            r.conf_w = fast_conf;
            r.clarity_w = fast_clarity;
        }
    }
    if params.enable_odd_meter
        && r.tempo.bpm > 0.0
        && let Some(plan) = crate::meter::plan(f, nc, &r, params, f.samples as f64 / SR as f64)
    {
        r.beats_t = plan.beats_t.clone();
        r.beats = plan.beats.clone();
        r.meter = plan.meter.clone();
        r.tempo.bpm = plan.bpm;
        r.odd = Some(plan);
    }
    r
}

/// The pulse confidence of every window, 0 to 1, from its pulse clarity.
fn pulse_confidence(clarity: &[f64], params: &Params) -> Vec<f64> {
    clarity
        .iter()
        .map(|c| ((c - params.clarity_from) / params.clarity_range).clamp(0.0, 1.0))
        .collect()
}

/// How strongly the beats of the grid alternate: the kick and snare onsets (`km`, the low and mid
/// bands) at the beats `beats` (frame indices, as `find_beats` made them), the ratio of the
/// stronger parity of the beats to the weaker, as the median over blocks of `meter_min_beats`
/// beats a half block apart. A block with no onset at all (a silent one) is left out; with no
/// block, or fewer beats than a block and a half, the ratio is 1 (no alternation).
///
/// Beats that are the eighth notes of a slower beat alternate: the even ones carry the drum, the
/// odd ones sit between.
pub fn km_parity(beats: &[usize], km: &[f64], params: &Params) -> f64 {
    let block = params.meter_min_beats;
    let hop = (block / 2).max(1);
    if block < 2 || beats.len() < block + hop {
        return 1.0;
    }
    let x = near_max(km, beats, params.near_frames);
    let mut ratios = Vec::new();
    let mut k = 0;
    while k + block <= x.len() {
        let b = &x[k..k + block];
        let even: f64 = b.iter().step_by(2).sum::<f64>() / block.div_ceil(2) as f64;
        let odd: f64 = b.iter().skip(1).step_by(2).sum::<f64>() / (block / 2) as f64;
        if even + odd > EPS {
            let (strong, weak) = if even > odd { (even, odd) } else { (odd, even) };
            ratios.push((strong + EPS) / (weak + EPS));
        }
        k += hop;
    }
    if ratios.is_empty() {
        1.0
    } else {
        median(&ratios)
    }
}

/// Whether the slow grid replaces the fast one: its meter is at least as sure as the fast grid's (the
/// reported confidences, from the unrounded logit difference),
/// and the slow path's own song pulse is at least `min_pulse`, so that a chart with a beat never
/// has a tempo confidence under `min_pulse`. (The other conditions are the fast grid's pulse and
/// `tempo::slow_candidate`.)
fn keeps_slow_grid(
    slow_meter_confidence: f64,
    fast_meter_confidence: f64,
    slow_pulse: f64,
    min_pulse: f64,
) -> bool {
    slow_meter_confidence >= fast_meter_confidence && slow_pulse >= min_pulse
}

/// The share of the sound that is percussive, smoothed (the energies are `float32`, so are the
/// smoothed ones and what is made of them), at each coarse frame.
fn percussive_curve(f: &Front, nf: usize, ctimes: &[f64], params: &Params) -> Vec<f64> {
    let smooth = |energy: &[f64]| -> Vec<f32> {
        gaussian_filter1d(&energy[..nf], params.percussive_sigma * FPS)
            .iter()
            .map(|&v| v as f32)
            .collect()
    };
    let (pe, he) = (smooth(&f.energy_p), smooth(&f.energy_h));
    let share: Vec<f64> = pe
        .iter()
        .zip(&he)
        .map(|(&p, &h)| f64::from(p / (p + h + EPS32)))
        .collect();
    let ftimes: Vec<f64> = (0..nf).map(|i| i as f64 / FPS).collect();
    ctimes.iter().map(|&t| interp(t, &ftimes, &share)).collect()
}

/// The brightness curve: the log of the centroid, between its 5th and 95th percentile over the
/// moments with sound, 0 to 1.
fn brightness_curve(cent: &[f64], loud01: &[f64], params: &Params) -> Vec<f64> {
    let lc: Vec<f64> = cent.iter().map(|c| (c + 1.0).log2()).collect();
    let sound: Vec<f64> = lc
        .iter()
        .zip(loud01)
        .filter(|&(_, &l)| l as f32 > params.bright_sound)
        .map(|(&c, _)| c)
        .collect();
    let (q5, q95) = if sound.is_empty() {
        (0.0, 1.0)
    } else {
        (
            percentile(&sound, params.bright_low_percentile),
            percentile(&sound, params.bright_high_percentile),
        )
    };
    lc.iter()
        .map(|c| ((c - q5) / (q95 - q5 + EPS)).clamp(0.0, 1.0))
        .collect()
}

/// `values` rounded to the 3 decimals the curves are written in.
fn r3(values: &[f64]) -> Vec<f64> {
    values.iter().map(|&v| round_to(v, 3)).collect()
}

/// The chart of the first `samples` samples of a `front` result (the whole song by default), as
/// if the song ended there. A prefix shorter than the first fine frame (`N / 2` samples) has no
/// frame at all, and its chart is [`Chart::empty`] of its duration. One shorter than the first
/// coarse frame (`CN / 2` samples) differs from that only in the events its onset streams find.
pub fn back(f: &Front, samples: Option<usize>) -> Chart {
    back_with(f, samples, &Params::default())
}

/// [`back`] with `params` in place of the defaults.
pub fn back_with(f: &Front, samples: Option<usize>, params: &Params) -> Chart {
    back_with_prior(f, samples, None, params)
}

/// [`back_with`] with a semantic prior. A prior that is `None`, empty, all rejected or holds
/// nothing a stage reads gives the very chart `back_with` gives, to the bit (`prior::effective`
/// sends all of them through the path of `None`).
pub fn back_with_prior(
    f: &Front,
    samples: Option<usize>,
    prior: Option<&SemanticPrior>,
    params: &Params,
) -> Chart {
    let sem = crate::prior::effective(prior, params);
    back_impl(f, samples, params, sem.as_ref()).0
}

/// The [`AnalysisBundle`] of the first `samples` samples of a `front` result: the chart `back_with`
/// makes (`AnalysisBundle::to_chart` gives it back, to the byte) in its blocks, with the
/// features the chart does not carry.
pub fn back_bundle_with(f: &Front, samples: Option<usize>, params: &Params) -> AnalysisBundle {
    back_bundle_with_prior(f, samples, None, params)
}

/// [`back_bundle_with`] with a semantic prior (see [`back_with_prior`]); the tempo block says
/// whether a prior took part (`prior_used`) and whether it moved the octave (`prior_shifted`).
pub fn back_bundle_with_prior(
    f: &Front,
    samples: Option<usize>,
    prior: Option<&SemanticPrior>,
    params: &Params,
) -> AnalysisBundle {
    let nc = cut(f, samples).2;
    let sem = crate::prior::effective(prior, params);
    let (chart, _, octave, r) = back_impl(f, samples, params, sem.as_ref());
    bundle::from_chart(
        chart,
        octave.as_ref(),
        r.odd.as_ref(),
        sem.is_some(),
        f,
        nc,
        params,
    )
}

/// [`back_with`] and the [`Diagnostics`] of the analysis; the chart is the same one, to the byte.
pub fn back_with_diag(f: &Front, samples: Option<usize>, params: &Params) -> (Chart, Diagnostics) {
    let (chart, nf, octave, _) = back_impl(f, samples, params, None);
    let diag = diagnostics(f, nf, &chart, octave, params);
    (chart, diag)
}

#[rustfmt::skip] // chart, frames it covers, octave evidence, rhythm
fn back_impl(
    f: &Front,
    samples: Option<usize>,
    params: &Params,
    sem: Option<&SanitizedPrior>,
) -> (
    Chart,
    usize,
    Option<OctaveEvidence>,
    Rhythm,
) {
    let (samples, nf, nc) = cut(f, samples);
    let duration = samples as f64 / SR as f64;
    let mut r = rhythm_with_prior(f, nf, nc, params, None, sem);
    let mut chart = Chart::empty(round_to(duration, 3));
    chart.tempo = r.tempo.clone();
    chart.beats = r.beats.clone();
    // The beatless hint fades the beat-driven visuals, not the grid: the beats stay where the
    // signal put them and only their confidence (and the beat curve) goes down.
    let beat_visual = sem.map_or(1.0, |s| s.beat_visual_weight(params));
    if beat_visual != 1.0 {
        for b in &mut chart.beats {
            b.confidence = round_to(b.confidence * beat_visual, 3);
            b.strength = round_to(b.strength * beat_visual, 3);
        }
    }
    chart.meter = r.meter.clone();
    chart.drum_weight = round_to(r.drum_weight, 3);

    let stack = feature_stack(&f.chroma[..nc], &f.timbre[..nc], &r.loud01, params);
    chart.sections = sections(
        &SectionInput {
            stack: &stack,
            ctimes: &r.ctimes,
            loud01: &r.loud01,
            beats_t: &r.beats_t,
            beats: &r.beats,
            meter_confidence: r.meter.confidence,
            duration,
        },
        params,
    );

    let [low, mid, high, harmonic] =
        [&r.odfs.low, &r.odfs.mid, &r.odfs.high, &r.odfs.harmonic].map(|odf| odf.as_slice());
    // The stream the drum measure read was picked already (`rhythm`).
    let picked = |stream: usize, odf: &[f64]| {
        if params.drum_stream.min(1) == stream {
            r.measured.clone()
        } else {
            pick(odf, params.pick_gaps[stream], params)
        }
    };
    // The phantom drums are weeded out after the picking (`drum::relabel`).
    let s = relabel(
        f,
        nf,
        r.drum_weight,
        &r.measured,
        params.pick_gaps[params.drum_stream.min(1)],
        Streams {
            low: picked(0, low),
            mid: picked(1, mid),
            high: pick(high, params.pick_gaps[2], params),
            harmonic: pick(harmonic, params.pick_gaps[3], params),
        },
        sem,
        params,
    );
    chart.streams.low.events = s.low;
    chart.streams.mid.events = s.mid;
    chart.streams.high.events = s.high;
    chart.streams.harmonic.events = s.harmonic;
    let voiced = voiced01(&r.loudness);
    chart.streams.phrase.events = phrase_starts(&stack, &r.ctimes, &voiced, params);
    chart.lead = lead_stream(
        f,
        nf,
        [
            &chart.streams.low.events,
            &chart.streams.mid.events,
            &chart.streams.high.events,
            &chart.streams.harmonic.events,
        ],
        &voiced,
        &r.ctimes,
        duration,
        params,
    );

    let bconf: Vec<f64> = r
        .ctimes
        .iter()
        .map(|&t| {
            if r.conf_w.is_empty() {
                0.0
            } else {
                interp(t, &r.ccenters, &r.conf_w) * beat_visual
            }
        })
        .collect();
    let feel_curve: Vec<f64> = r
        .ctimes
        .iter()
        .map(|&t| interp(t, &r.fcenters, &r.feels))
        .collect();
    chart.curves = Curves {
        hop: round_to(CHOP as f64 / SR as f64, 6),
        loudness: r3(&r.loud01),
        brightness: r3(&brightness_curve(&f.cent[..nc], &r.loud01, params)),
        percussive: r3(&percussive_curve(f, nf, &r.ctimes, params)),
        beat_conf: r3(&bconf),
        feel: r3(&feel_curve),
        harmonic_change: r3(&crate::curves::harmonic_change(
            &f.chroma[..nc],
            &f.k_power[..nc],
        )),
        note_density: r3(&crate::curves::note_density(
            &chart.streams.harmonic.events,
            &chart.streams.mid.events,
            nc,
            duration,
        )),
        swell: r3(&crate::loudness::swell(&r.short_term)),
        drum_weight: r3(&crate::drum::weight_curve(
            f,
            nf,
            r.drum_weight,
            &r.measured,
            params.pick_gaps[params.drum_stream.min(1)],
            &r.ctimes,
            sem,
            params,
        )),
    };
    chart.lra = round_to(crate::loudness::loudness_range(&r.short_term), 2);
    let spans: Vec<[f64; 2]> = chart.sections.iter().map(|s| [s.start, s.end]).collect();
    chart.section_loudness_lu = crate::loudness::section_loudness_lu(
        &f.k_power[..nc],
        &r.momentary,
        &r.ctimes,
        &spans,
        r.loudness.gate,
    )
    .iter()
    .map(|&v| round_to(v, 2))
    .collect();
    chart.loudness_p10 = round_to(
        crate::loudness::p10_of_voiced(&r.loud01, &r.loudness.voiced),
        3,
    );
    chart.silent_spans = r
        .loudness
        .silent_spans
        .iter()
        .map(|&[a, b]| [round_to(a, 3), round_to(b, 3)])
        .collect();
    // The kick rolls are read from the grid that ships and write nothing back into it.
    chart.kick_rolls = crate::kick_roll::detect(
        &r.odfs.low,
        &r.beats_t,
        &chart.curves.percussive,
        chart.curves.hop,
        params,
    );
    (chart, nf, r.octave.take(), r)
}

/// [`back_with_prior`] of the whole song with upstream's meter tree (PR #1071), made from the
/// same `Rhythm`; `None` for a song shorter than one tempo window. On no default path: the
/// analyzer's beats stay the clock.
pub fn back_with_meter_tree(f: &Front, prior: Option<&SemanticPrior>, params: &Params) -> Chart {
    let sem = crate::prior::effective(prior, params);
    let (mut chart, nf, _, r) = back_impl(f, None, params, sem.as_ref());
    if nf >= tempo_window(params) {
        chart.meter_tree = Some(crate::meter_tree::timeline(f, &r));
    }
    chart
}

/// The frames at which the beats `found` skipped a beat: the middle of every step longer than
/// `skipped_beat` periods (the period at the step's start). Used for the beats here and for the
/// eighth notes of the meter search (`meter.rs`).
///
/// `skipped_beat` is 1.5 because the step is read as the nearest whole number of periods: a step
/// of `g` periods is one beat for `g < 1.5` and two for `g > 1.5`, and 1.5 is the exact edge
/// between the two. The comparison stays the float expression `gap > skipped_beat * period`, so
/// that exactly 1.5 periods is one beat and the next float above it is two.
pub(crate) fn skipped_midpoints<'a>(
    found: &'a [usize],
    period: &'a [f64],
    skipped_beat: f64,
) -> impl Iterator<Item = usize> + 'a {
    found
        .windows(2)
        .filter(move |w| (w[1] - w[0]) as f64 > skipped_beat * period[w[0]])
        .map(|w| (w[0] + w[1]) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slow_grid_is_kept_only_when_its_meter_is_as_sure() {
        assert!(keeps_slow_grid(1.0, 0.35, 1.0, 0.3));
        assert!(keeps_slow_grid(0.5, 0.5, 1.0, 0.3));
        assert!(!keeps_slow_grid(0.34, 0.35, 1.0, 0.3));
    }

    /// A strength at every frame of 400, with `hit(i)` the strength at the beat `i` (the beats are
    /// the frames 10, 20, 30, ...).
    fn parity_of(n: usize, hit: impl Fn(usize) -> f64) -> f64 {
        let p = Params::default();
        let beats: Vec<usize> = (1..=n).map(|i| i * 10).collect();
        let mut km = vec![0.0; (n + 2) * 10];
        for (i, &f) in beats.iter().enumerate() {
            km[f] = hit(i);
        }
        km_parity(&beats, &km, &p)
    }

    #[test]
    fn beats_that_alternate_in_strength_read_as_a_parity() {
        // Even beats at 1, odd at 0.25: a ratio of 4.
        let r = parity_of(48, |i| if i % 2 == 0 { 1.0 } else { 0.25 });
        assert!((r - 4.0).abs() < 1e-6, "{r}");
        // Either parity may be the strong one.
        let r = parity_of(48, |i| if i % 2 == 1 { 1.0 } else { 0.25 });
        assert!((r - 4.0).abs() < 1e-6, "{r}");
        // Equal beats: 1.
        assert!((parity_of(48, |_| 0.7) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn an_odd_block_averages_each_parity_over_its_own_beats() {
        // A block of 15 beats has 8 even and 7 odd ones: the even ones at 1 and the odd at 0.25
        // are a ratio of 4, not 4 * 7 / 8.
        let p = Params {
            meter_min_beats: 15,
            ..Params::default()
        };
        let beats: Vec<usize> = (1..=48).map(|i| i * 10).collect();
        let mut km = vec![0.0; 50 * 10];
        for (i, &f) in beats.iter().enumerate() {
            km[f] = if i % 2 == 0 { 1.0 } else { 0.25 };
        }
        let r = km_parity(&beats, &km, &p);
        assert!((r - 4.0).abs() < 1e-6, "{r}");
    }

    #[test]
    fn too_few_or_silent_beats_have_no_parity() {
        let strong_weak = |i: usize| if i.is_multiple_of(2) { 1.0 } else { 0.1 };
        // 16 + 8 = 24 beats are the least; 23 are not enough.
        assert_eq!(parity_of(23, strong_weak), 1.0);
        assert!(parity_of(24, strong_weak) > 5.0);
        // Nothing at the beats: every block is silent, the ratio is 1.
        assert_eq!(parity_of(48, |_| 0.0), 1.0);
        // A silent half does not dilute the alternation of the rest: the median of the blocks
        // that sound.
        let r = parity_of(80, |i| {
            if i >= 32 {
                0.0
            } else if i % 2 == 0 {
                1.0
            } else {
                0.25
            }
        });
        assert!((r - 4.0).abs() < 1e-6, "{r}");
    }

    #[test]
    fn the_parity_candidate_is_off_at_an_infinite_ratio() {
        let mut p = Params::default();
        assert!(p.validate().is_ok());
        p.slow_parity_ratio = f64::INFINITY;
        assert!(p.validate().is_ok());
        p.slow_parity_ratio = f64::NAN;
        assert!(p.validate().is_err());
        p.slow_parity_ratio = 0.9;
        assert!(p.validate().is_err());
    }

    #[test]
    fn the_slow_grid_is_not_kept_when_its_pulse_is_under_the_minimum() {
        // The invariant: a chart with a tempo has a tempo confidence of at least `min_pulse`. A
        // slow path whose song pulse is under it cannot replace a fast grid that had one.
        assert!(!keeps_slow_grid(1.0, 0.0, 0.29, 0.3));
        assert!(keeps_slow_grid(1.0, 0.0, 0.3, 0.3));
    }

    #[test]
    fn the_confidence_is_that_of_the_clarity_it_is_given() {
        // The same function reads the fast and the slow path's clarity, so a chart that keeps the
        // slow grid carries the confidence of the slow path (beats, `tempo.confidence`, curve).
        let p = Params::default();
        let fast = [p.clarity_from, p.clarity_from + 0.5 * p.clarity_range];
        let slow = [
            p.clarity_from + p.clarity_range,
            p.clarity_from + p.clarity_range,
        ];
        let near = |got: Vec<f64>, want: [f64; 2]| {
            assert!(
                got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-9),
                "{got:?}"
            );
        };
        near(pulse_confidence(&fast, &p), [0.0, 0.5]);
        near(pulse_confidence(&slow, &p), [1.0, 1.0]);
        assert!(pulse_confidence(&[], &p).is_empty());
    }

    /// `skipped_beat` is the exact edge between one beat and two: a step of `g` periods is read as
    /// the nearest whole number of beats, so it is a skipped beat only when `g` is over 1.5.
    #[test]
    fn skipped_beat_is_the_edge_between_one_beat_and_two() {
        let skipped_beat = Params::default().skipped_beat;
        assert_eq!(skipped_beat, 1.5);
        let at = |gap: usize, period: f64| -> Vec<usize> {
            skipped_midpoints(&[10, 10 + gap], &vec![period; 11 + gap], skipped_beat).collect()
        };
        // Exactly 1.5 periods (6 frames of a 4-frame period) is one beat: nothing is put back.
        assert_eq!(at(6, 4.0), Vec::<usize>::new());
        // The next float above 1.5 periods (the period one float below) is two beats.
        assert_eq!(at(6, 4.0_f64.next_down()), vec![13]);
        // And from the other side: the gap's own float above 1.5 times the period.
        assert_eq!(at(7, 4.0), vec![13]);
        assert_eq!(at(5, 4.0), Vec::<usize>::new());
        // The same as the nearest whole number of periods, away from the tie.
        for g in 2..400usize {
            for k in 1..=40 {
                let period = 1.0 + k as f64 * 0.37;
                let ratio = g as f64 / period;
                if (ratio - 1.5).abs() < 1e-9 {
                    continue;
                }
                let two_or_more = ratio.round() >= 2.0;
                assert_eq!(
                    !at(g, period).is_empty(),
                    two_or_more,
                    "gap {g} period {period}"
                );
            }
        }
    }

    /// The beat path puts a skipped beat back on the same edge (`Params::skipped_beat`): beats six
    /// frames apart under a period of exactly 4 are kept, under one float less than 4 the middle
    /// beat is put back.
    #[test]
    fn find_beats_puts_a_beat_back_only_over_one_and_a_half_periods() {
        let p = Params::default();
        assert_eq!(p.skipped_beat, 1.5);
        let n = 80;
        let odf: Vec<f64> = (0..n)
            .map(|i| if i % 6 == 3 { 50.0 } else { 0.0 })
            .collect();
        let km = vec![0.0; n];
        let exact = find_beats(&odf, &km, &vec![4.0; n], &p);
        let below = find_beats(&odf, &km, &vec![4.0_f64.next_down(); n], &p);
        assert!(exact.windows(2).all(|w| w[1] - w[0] == 6), "{exact:?}");
        assert!(below.len() > exact.len(), "{below:?} vs {exact:?}");
        assert!(below.windows(2).all(|w| w[1] - w[0] == 3), "{below:?}");
    }

    /// The half-beat check runs on more than `half_beat_span / 2` beats (the span's own half, which is
    /// 8 at the default span of 16, the number the check once had as a field of its own): with
    /// nine half-beat points it runs under a span of 16 (9 > 8) and not under a span of 18 (9 > 9
    /// is false). Here the kick and snare sit on the half-beat points, so a check that runs
    /// moves the beats onto them.
    #[test]
    fn the_half_beat_check_needs_more_than_half_a_span_of_beats() {
        let n = 63;
        let odf: Vec<f64> = (0..n)
            .map(|i| if i % 6 == 3 { 50.0 } else { 0.0 })
            .collect();
        let km: Vec<f64> = (0..n).map(|i| if i % 6 == 0 { 1.0 } else { 0.0 }).collect();
        let period = vec![6.0; n];
        let at = |span: usize| {
            let p = Params {
                half_beat_span: span,
                near_frames: 1,
                ..Params::default()
            };
            find_beats(&odf, &km, &period, &p)
        };
        // Ten beats here: nine half-beat points.
        let plain = at(18);
        assert_eq!(plain.len(), 10, "{plain:?}");
        assert!(plain.iter().all(|f| f % 6 == 3), "{plain:?}");
        let moved = at(16);
        assert!(moved.iter().all(|f| f % 6 == 0), "{moved:?}");
        assert_eq!(Params::default().half_beat_span / 2, 8);
    }
}
