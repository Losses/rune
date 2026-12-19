//! Synthetic songs of the genres the analyzer is to be fixed for (piano, rubato, soft and
//! ambient music), built with known beats and onsets, and what the analyzer says of them.
//!
//! Every assertion records the current value, wrong ones included, with a comment saying so; a
//! fix that changes a case flips its assertion. The generators make a piano of additive partials with a
//! hammer noise, a soft piano and a pad, a simple drum kit, a beat grid with a tempo curve, and a
//! score with a bass, chords and melody. Songs are short (20 s at most) to keep the tests quick.
//!
//! Tolerances are wide enough to be stable across platforms (the signals are made with `f64`
//! sines and exponentials, whose last bits may differ) and narrow enough to catch a change of
//! the analyzer's behaviour.

#[path = "support/metrics.rs"]
mod metrics;

use chart_analyzer::back::back_with;
use chart_analyzer::chart::Chart;
use chart_analyzer::front::front_with;
use chart_analyzer::{Params, analyze_with};
use std::f64::consts::TAU;

const SR: f64 = 22050.0;

/// The `Params` the songs of `read` are analysed with: the defaults.
fn analysis_params() -> Params {
    Params::default()
}

/// A small linear congruential generator in `-0.5..0.5`, so that the songs are the same every run.
struct Lcg(u32);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f64 / (1u32 << 24) as f64 - 0.5
    }
}

struct Note {
    t: f64,
    midi: f64,
    vel: f64,
    dur: f64,
}

#[derive(Clone, Copy)]
struct Tone {
    /// Attack time constant (s): 0 is instant (a hammer), more is bowed or a pad.
    attack: f64,
    /// Hammer noise level relative to the velocity.
    hammer: f64,
    partials: usize,
    /// Base decay rate (1/s) at A4; lower notes decay slower.
    decay: f64,
}

const PIANO: Tone = Tone {
    attack: 0.0,
    hammer: 0.25,
    partials: 12,
    decay: 1.2,
};
const SOFT_PIANO: Tone = Tone {
    attack: 0.025,
    hammer: 0.0,
    partials: 10,
    decay: 0.8,
};
const PAD: Tone = Tone {
    attack: 1.2,
    hammer: 0.0,
    partials: 8,
    decay: 0.0,
};

/// Adds `notes` to `x` as additive partials (slightly inharmonic, the higher ones decaying faster)
/// with a release after `dur`, and a short high-passed noise at the start of a hammered tone.
fn render(x: &mut [f64], notes: &[Note], tone: Tone, rng: &mut Lcg) {
    for n in notes {
        let f0 = 440.0 * 2f64.powf((n.midi - 69.0) / 12.0);
        let start = (n.t * SR) as usize;
        let len = ((n.dur + 0.3) * SR) as usize;
        let decay = tone.decay * (f0 / 440.0).powf(0.5);
        let inharmonicity = 0.0004;
        for k in 1..=tone.partials {
            let kf = k as f64;
            let fk = kf * f0 * (1.0 + inharmonicity * kf * kf).sqrt();
            if fk > 10000.0 {
                break;
            }
            let amp = n.vel / kf.powf(1.3);
            let dk = decay * (1.0 + 0.35 * kf);
            let phase = rng.next() * TAU;
            for i in 0..len {
                let Some(v) = x.get_mut(start + i) else { break };
                let t = i as f64 / SR;
                let att = if tone.attack > 0.0 {
                    1.0 - (-t / tone.attack).exp()
                } else {
                    1.0
                };
                let rel = if t > n.dur {
                    (-(t - n.dur) / 0.08).exp()
                } else {
                    1.0
                };
                *v += amp * att * rel * (-dk * t).exp() * (TAU * fk * t + phase).sin();
            }
        }
        if tone.hammer > 0.0 {
            let mut prev = 0.0;
            for i in 0..(0.006 * SR) as usize {
                let Some(v) = x.get_mut(start + i) else { break };
                let w = rng.next();
                let hp = w - prev;
                prev = w;
                *v += tone.hammer * n.vel * hp * (-(i as f64 / SR) / 0.0015).exp();
            }
        }
    }
}

/// A kick (70 Hz, with a 2.5 kHz snare-like partial on every second beat) on each beat and a 6 kHz
/// tick a quarter second later.
fn drums(x: &mut [f64], beats: &[f64]) {
    for (k, &b) in beats.iter().enumerate() {
        for (start, weight, decay, hz, second) in [
            (
                b,
                1.0,
                0.05,
                70.0,
                if k % 2 == 1 { Some(2500.0) } else { None },
            ),
            (b + 0.25, 0.2, 0.02, 6000.0, None),
        ] {
            let first = (start * SR).ceil() as usize;
            for i in first..(first + (0.4 * SR) as usize).min(x.len()) {
                let t = i as f64 / SR - start;
                let tone = (TAU * hz * t).sin() + second.map_or(0.0, |s| 0.8 * (TAU * s * t).sin());
                x[i] += 0.5 * weight * (-t / decay).exp() * tone;
            }
        }
    }
}

/// `n` beat times from `t0` with a local tempo `bpm(b)` (`b` in beats).
fn warp(n: usize, bpm: impl Fn(f64) -> f64, t0: f64) -> Vec<f64> {
    let mut t = t0;
    let mut out = vec![t];
    let steps = 100;
    for k in 0..n - 1 {
        for s in 0..steps {
            let b = k as f64 + s as f64 / steps as f64;
            t += 60.0 / bpm(b) / steps as f64;
        }
        out.push(t);
    }
    out
}

/// A chord progression (I-vi-IV-V in C) with a melody: a bass held through each bar, a chord on
/// beats 1 and 3, and a melody note on each beat (and one between beats if `eighths`).
fn piano_score(beats: &[f64], rng: &mut Lcg, eighths: bool) -> Vec<Note> {
    piano_score_in(beats, rng, eighths, 4)
}

/// [`piano_score`] in bars of `per_bar` beats (4 or 3; the chord is on beats 1 and 3 in 4, on
/// beat 1 in 3).
fn piano_score_in(beats: &[f64], rng: &mut Lcg, eighths: bool, per_bar: usize) -> Vec<Note> {
    let chords: [[f64; 3]; 4] = [
        [60., 64., 67.],
        [57., 60., 64.],
        [53., 57., 60.],
        [55., 59., 62.],
    ];
    let mut notes = vec![];
    for (k, &bt) in beats.iter().enumerate() {
        let (bar, pos) = (k / per_bar, k % per_bar);
        let ch = chords[bar % 4];
        let next = beats.get(k + 1).copied().unwrap_or(bt + 0.8);
        let ibi = next - bt;
        let accent = if pos == 0 { 1.0 } else { 0.7 };
        if pos == 0 {
            notes.push(Note {
                t: bt,
                midi: ch[0] - 24.0,
                vel: 0.5 * accent,
                dur: per_bar as f64 * ibi,
            });
        }
        if pos == 0 || (per_bar == 4 && pos == 2) {
            for &m in &ch {
                notes.push(Note {
                    t: bt + 0.01 * rng.next(),
                    midi: m,
                    vel: 0.18 * accent,
                    dur: 2.0 * ibi,
                });
            }
        }
        let scale = [72., 74., 76., 77., 79., 81., 83., 84.];
        let m1 = scale[(k * 3 + bar) % 8];
        notes.push(Note {
            t: bt,
            midi: m1,
            vel: 0.35 * accent * (0.85 + 0.3 * (rng.next() + 0.5)),
            dur: ibi,
        });
        if eighths {
            let m2 = scale[(k * 3 + bar + 2) % 8];
            notes.push(Note {
                t: bt + ibi / 2.0,
                midi: m2,
                vel: 0.25 * (0.85 + 0.3 * (rng.next() + 0.5)),
                dur: ibi / 2.0,
            });
        }
    }
    notes
}

/// The note onsets, those within 30 ms of the one before merged.
fn onsets_of(notes: &[Note]) -> Vec<f64> {
    metrics::merge_close(&notes.iter().map(|n| n.t).collect::<Vec<_>>(), 0.03)
}

/// The samples, scaled so that the peak is `peak` (a linear level, 1 is full scale).
fn finish(x: &[f64], peak: f64) -> Vec<f32> {
    let top = x.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(1e-9);
    x.iter().map(|v| (peak * v / top) as f32).collect()
}

/// A level in dB relative to full scale as a linear one.
fn db(level: f64) -> f64 {
    10f64.powf(level / 20.0)
}

/// What the analyzer said of a song, against its truth.
struct Read {
    chart: Chart,
    /// Beat F against the true beats (0 with none), and against twice and half their tempo.
    beat_f: f64,
    beat_f_double: f64,
    beat_f_half: f64,
    harmonic_f: f64,
    /// Events per second.
    low: f64,
    mid: f64,
    high: f64,
    harmonic: f64,
    percussive: f64,
    confident_beats: usize,
}

fn read(name: &str, x: &[f64], peak: f64, beats: &[f64], onsets: &[f64]) -> Read {
    let (samples, params) = (finish(x, peak), analysis_params());
    let chart = back_with(&front_with(&samples, &params), None, &params);
    let est: Vec<f64> = chart.beats.iter().map(|b| b.t).collect();
    let double: Vec<f64> = beats
        .windows(2)
        .flat_map(|w| [w[0], (w[0] + w[1]) / 2.0])
        .chain(beats.last().copied())
        .collect();
    let half: Vec<f64> = beats.iter().step_by(2).copied().collect();
    let harmonic: Vec<f64> = chart.streams.harmonic.events.iter().map(|e| e[0]).collect();
    let rate = |n: usize| n as f64 / chart.duration;
    let r = Read {
        beat_f: metrics::beat_f(beats, &est),
        beat_f_double: metrics::beat_f(&double, &est),
        beat_f_half: metrics::beat_f(&half, &est),
        harmonic_f: metrics::prf(onsets, &harmonic, metrics::ONSET_WINDOW).f,
        low: rate(chart.streams.low.events.len()),
        mid: rate(chart.streams.mid.events.len()),
        high: rate(chart.streams.high.events.len()),
        harmonic: rate(chart.streams.harmonic.events.len()),
        percussive: metrics::mean(&chart.curves.percussive).unwrap_or(0.0),
        confident_beats: chart.beats.iter().filter(|b| b.confidence >= 0.5).count(),
        chart,
    };
    println!(
        "{name}: bpm {} conf {} feel {} | beats {} (true {}) F {:.2} x2 {:.2} /2 {:.2} confident {} meter {}/{} | \
         harmonic F {:.2} | ev/s low {:.2} mid {:.2} high {:.2} harmonic {:.2} | percussive {:.2} | sections {}",
        r.chart.tempo.bpm,
        r.chart.tempo.confidence,
        r.chart.tempo.feel,
        r.chart.beats.len(),
        beats.len(),
        r.beat_f,
        r.beat_f_double,
        r.beat_f_half,
        r.confident_beats,
        r.chart.meter.beats_per_bar,
        r.chart.meter.confidence,
        r.harmonic_f,
        r.low,
        r.mid,
        r.high,
        r.harmonic,
        r.percussive,
        r.chart.sections.len(),
    );
    r
}

const SECS: f64 = 20.0;

fn samples(secs: f64) -> Vec<f64> {
    vec![0.0; (secs * SR) as usize]
}

/// Evenly spaced beats from `t0`, `ibi` apart, ending before `secs - 1`.
fn grid(t0: f64, ibi: f64, secs: f64) -> Vec<f64> {
    (0..((secs - 1.0 - t0) / ibi) as usize)
        .map(|k| t0 + ibi * k as f64)
        .collect()
}

/// A metered piano song at `bpm`, with eighth notes in the melody.
fn metered_piano(bpm: f64) -> Read {
    let beats = grid(0.5, 60.0 / bpm, SECS);
    let mut rng = Lcg(11);
    let mut x = samples(SECS);
    let notes = piano_score(&beats, &mut rng, true);
    render(&mut x, &notes, PIANO, &mut rng);
    read(&format!("piano{bpm}"), &x, 0.8, &beats, &onsets_of(&notes))
}

/// A waltz-like piano in 3/4 at `bpm`, with eighth notes in the melody.
fn waltz_piano(bpm: f64) -> Read {
    let beats = grid(0.5, 60.0 / bpm, SECS);
    let mut rng = Lcg(23);
    let mut x = samples(SECS);
    let notes = piano_score_in(&beats, &mut rng, true, 3);
    render(&mut x, &notes, PIANO, &mut rng);
    read(&format!("waltz{bpm}"), &x, 0.8, &beats, &onsets_of(&notes))
}

/// Rubato piano: 72 bpm with a slow sway of +-20 % (16 beats a period) and a ritardando of 35 % at
/// the end of each 8-beat phrase.
fn rubato_piano() -> Read {
    let bpm = |b: f64| {
        let sway = 72.0 * (1.0 + 0.2 * (TAU * b / 16.0).sin());
        let phase = b % 8.0;
        if phase > 6.0 {
            sway * (1.0 - 0.35 * (phase - 6.0) / 2.0)
        } else {
            sway
        }
    };
    let beats: Vec<f64> = warp(52, bpm, 0.5)
        .into_iter()
        .filter(|&t| t < SECS - 1.0)
        .collect();
    let mut rng = Lcg(13);
    let mut x = samples(SECS);
    let notes = piano_score(&beats, &mut rng, true);
    render(&mut x, &notes, PIANO, &mut rng);
    read("rubato_piano", &x, 0.8, &beats, &onsets_of(&notes))
}

/// Soft legato piano: slow attack, no hammer, a quarter-note melody at 66 bpm with a light sway
/// (+-12 %).
fn soft_legato() -> Read {
    let bpm = |b: f64| 66.0 * (1.0 + 0.12 * (TAU * b / 12.0).sin());
    let beats: Vec<f64> = warp(56, bpm, 0.5)
        .into_iter()
        .filter(|&t| t < SECS - 1.0)
        .collect();
    let mut rng = Lcg(17);
    let mut x = samples(SECS);
    let notes = piano_score(&beats, &mut rng, false);
    render(&mut x, &notes, SOFT_PIANO, &mut rng);
    read("soft_legato", &x, 0.8, &beats, &onsets_of(&notes))
}

/// An ambient pad: a chord change every 4 s, a slow attack, no onsets, and noise 50 dB under the
/// pad's RMS. The "onsets" are the chord changes.
fn pad_with_noise_floor(noise_db: f64) -> Read {
    let mut rng = Lcg(19);
    let chords: [[f64; 4]; 4] = [
        [48., 60., 64., 67.],
        [45., 57., 60., 64.],
        [41., 57., 60., 65.],
        [43., 55., 59., 62.],
    ];
    let mut notes = vec![];
    for k in 0..5 {
        for &m in &chords[k % 4] {
            notes.push(Note {
                t: 0.2 + 4.0 * k as f64,
                midi: m,
                vel: 0.2,
                dur: 4.2,
            });
        }
    }
    let mut x = samples(SECS);
    render(&mut x, &notes, PAD, &mut rng);
    let rms = (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt();
    // The generator's noise is uniform in -0.5..0.5, whose RMS is 1 / sqrt(12).
    let gain = rms * db(noise_db) * 12f64.sqrt();
    for v in x.iter_mut() {
        *v += gain * rng.next();
    }
    let changes: Vec<f64> = (0..5).map(|k| 0.2 + 4.0 * k as f64).collect();
    read("pad", &x, 0.8, &[], &changes)
}

/// The piano of `metered_piano(72.0)` at a peak of -45 dBFS.
fn pianissimo() -> Read {
    let beats = grid(0.5, 60.0 / 72.0, SECS);
    let mut rng = Lcg(11);
    let mut x = samples(SECS);
    let notes = piano_score(&beats, &mut rng, true);
    render(&mut x, &notes, PIANO, &mut rng);
    read("pianissimo", &x, db(-45.0), &beats, &onsets_of(&notes))
}

/// Drums and the piano on the same beats, at 100 bpm.
fn drums_and_piano_beats() -> Vec<f64> {
    (0..32)
        .map(|k| 0.3 + 0.6 * k as f64)
        .filter(|&t| t < SECS - 1.0)
        .collect()
}

fn drums_and_piano() -> Read {
    let beats = drums_and_piano_beats();
    let mut rng = Lcg(7);
    let mut x = samples(SECS);
    let notes = piano_score(&beats, &mut rng, true);
    render(&mut x, &notes, PIANO, &mut rng);
    drums(&mut x, &beats);
    read("drums_and_piano", &x, 0.8, &beats, &onsets_of(&notes))
}

/// Drums alone at 120 bpm.
fn drums_only_beats() -> Vec<f64> {
    (0..39).map(|k| 0.25 + 0.5 * k as f64).collect()
}

fn drums_only() -> Read {
    let beats = drums_only_beats();
    let mut x = samples(SECS);
    drums(&mut x, &beats);
    read("drums_only", &x, 0.8, &beats, &beats)
}

/// An ambient intro (0 to 4 s), drums at 100 bpm (4 to 10 s), a rubato piano bridge (10 to 15 s)
/// and drums again (15 to 20 s). The truth beats are those of the drum and the bridge parts.
fn mixed() -> Read {
    let mut rng = Lcg(23);
    let mut x = samples(SECS);
    let pad: Vec<Note> = [48.0, 60.0, 64.0, 67.0]
        .iter()
        .map(|&midi| Note {
            t: 0.2,
            midi,
            vel: 0.2,
            dur: 3.8,
        })
        .collect();
    render(&mut x, &pad, PAD, &mut rng);
    let mut beats: Vec<f64> = (0..10)
        .map(|k| 4.2 + 0.6 * k as f64)
        .filter(|&t| t < 10.0)
        .collect();
    drums(&mut x, &beats);
    let bridge: Vec<f64> = warp(12, |b| 72.0 * (1.0 + 0.2 * (TAU * b / 8.0).sin()), 10.2)
        .into_iter()
        .filter(|&t| t < 15.0)
        .collect();
    let notes = piano_score(&bridge, &mut rng, true);
    render(&mut x, &notes, PIANO, &mut rng);
    let last: Vec<f64> = (0..9)
        .map(|k| 15.2 + 0.6 * k as f64)
        .filter(|&t| t < 19.0)
        .collect();
    drums(&mut x, &last);
    beats.extend(&bridge);
    beats.extend(&last);
    read("mixed", &x, 0.8, &beats, &[])
}

fn near(got: f64, want: f64, tol: f64, what: &str) {
    assert!(
        (got - want).abs() <= tol,
        "{what}: {got} is not {want} +- {tol}"
    );
}

/// The chart has one beat for each true one, each within `tol` s of it (the pin of drums, whose
/// beats are as sharp as the analyzer's grid allows).
fn beats_within(r: &Read, truth: &[f64], tol: f64) {
    assert_eq!(r.chart.beats.len(), truth.len(), "the number of beats");
    for (b, &t) in r.chart.beats.iter().zip(truth) {
        assert!(
            (b.t - t).abs() <= tol,
            "beat at {} is {:.1} ms from the true one at {t}",
            b.t,
            (b.t - t).abs() * 1000.0
        );
    }
}

fn class(r: &Read, truth_bpm: f64) -> metrics::TempoClass {
    metrics::tempo_class(r.chart.tempo.bpm, truth_bpm)
}

#[test]
fn metered_piano_60_reads_double() {
    let r = metered_piano(60.0);
    // today: reads 120 (double), with full confidence; a fix flips this to 60 (ok).
    near(r.chart.tempo.bpm, 119.97, 3.0, "bpm");
    assert_eq!(class(&r, 60.0), metrics::TempoClass::Double);
    assert!(r.chart.tempo.confidence >= 0.9);
    // today: the beats fit the doubled grid (F 0.95), not the true one (F 0.63).
    near(r.beat_f, 0.63, 0.12, "beat F");
    assert!(
        r.beat_f_double >= 0.85,
        "beat F at double {}",
        r.beat_f_double
    );
    assert!(
        r.chart.beats.len() >= 34,
        "{} beats for 18 true ones",
        r.chart.beats.len()
    );
}

#[test]
fn metered_piano_72_reads_double() {
    let r = metered_piano(72.0);
    // today: reads 144 (double); a fix flips this to 72 (ok).
    near(r.chart.tempo.bpm, 144.04, 4.0, "bpm");
    assert_eq!(class(&r, 72.0), metrics::TempoClass::Double);
    near(r.beat_f, 0.64, 0.12, "beat F");
    assert!(
        r.beat_f_double >= 0.85,
        "beat F at double {}",
        r.beat_f_double
    );
}

#[test]
fn metered_piano_96_reads_right() {
    let r = metered_piano(96.0);
    // today: right (96, ok), with the beats on the truth.
    near(r.chart.tempo.bpm, 96.03, 2.0, "bpm");
    assert_eq!(class(&r, 96.0), metrics::TempoClass::Ok);
    assert!(r.beat_f >= 0.9, "beat F {}", r.beat_f);
    assert!(r.harmonic_f >= 0.85, "harmonic onset F {}", r.harmonic_f);
}

#[test]
fn waltz_piano_72_reads_in_four() {
    let r = waltz_piano(72.0);
    // today: a 3/4 piece at 72 bpm is read at double tempo (144) and as 4/4, with a meter
    // confidence of 0.31 (the true meter is 3); a fix flips the tempo to 72 (ok) and the
    // meter to 3. (At 96 and 120 bpm the same score reads right: 3/4, confidence 1.)
    near(r.chart.tempo.bpm, 144.04, 4.0, "bpm");
    assert_eq!(class(&r, 72.0), metrics::TempoClass::Double);
    assert_eq!(r.chart.meter.beats_per_bar, 4, "today's reading is 4/4");
    near(r.chart.meter.confidence, 0.31, 0.15, "meter confidence");
    near(r.beat_f, 0.64, 0.12, "beat F");
}

#[test]
fn rubato_piano_gets_a_steady_grid() {
    let r = rubato_piano();
    // today: a steady 118 bpm grid with full confidence on music that sways by +-20 %; about half
    // the beats are off the truth (F 0.50), and 38 beats are put where 22 were played. A pulse
    // per passage would change this.
    near(r.chart.tempo.bpm, 117.63, 6.0, "bpm");
    near(r.beat_f, 0.50, 0.12, "beat F");
    assert!(
        (30..=46).contains(&r.chart.beats.len()),
        "{} beats",
        r.chart.beats.len()
    );
    // today: the meter is not believed (confidence 0.11), a third of the beats are confident.
    assert!(
        r.chart.meter.confidence < 0.3,
        "meter confidence {}",
        r.chart.meter.confidence
    );
    assert!(
        r.confident_beats <= 20,
        "{} confident beats",
        r.confident_beats
    );
}

#[test]
fn soft_legato_piano_reads_right_with_doubt() {
    let r = soft_legato();
    // today: right (66.6 bpm, ok) and on the beats, but with a tempo confidence of 0.64 and half
    // of the beats under 0.5.
    near(r.chart.tempo.bpm, 66.63, 2.0, "bpm");
    assert_eq!(class(&r, 66.0), metrics::TempoClass::Ok);
    assert!(r.beat_f >= 0.9, "beat F {}", r.beat_f);
    near(r.chart.tempo.confidence, 0.64, 0.15, "tempo confidence");
    assert!(
        r.confident_beats <= 18,
        "{} confident beats",
        r.confident_beats
    );
}

#[test]
fn pad_with_a_noise_floor_gets_beats_and_drums() {
    let r = pad_with_noise_floor(-50.0);
    // today: a pad with no beat at all gets a tempo of 229 bpm (outside 60-200), 76 beats (45 of
    // them confident) and 14 drum events a second (low 2.5, mid 7.3, high 4.8). A fix takes
    // them away: no beat with confidence >= 0.5 and a phantom-drum rate below the solo-piano one.
    assert!(r.chart.tempo.bpm > 200.0, "bpm {}", r.chart.tempo.bpm);
    assert!(r.chart.beats.len() >= 50, "{} beats", r.chart.beats.len());
    assert!(
        r.confident_beats >= 30,
        "{} confident beats",
        r.confident_beats
    );
    assert!(
        r.low + r.mid + r.high >= 9.0,
        "drum events/s {}",
        r.low + r.mid + r.high
    );
    assert!(r.mid >= 4.0, "mid events/s {}", r.mid);
    // today: the harmonic stream also invents events on the pad, 6.5 a second (130 for 5 chord
    // changes), and almost none is at a chord change (onset F 0.03).
    assert!(r.harmonic >= 4.0, "harmonic events/s {}", r.harmonic);
    assert!(r.harmonic_f < 0.1, "harmonic onset F {}", r.harmonic_f);
}

#[test]
fn pianissimo_piano_reads_as_loud_piano_does() {
    let r = pianissimo();
    // today: the level makes no difference (the analyzer normalizes): 144 bpm, double, as at -2 dB.
    near(r.chart.tempo.bpm, 144.04, 4.0, "bpm");
    assert_eq!(class(&r, 72.0), metrics::TempoClass::Double);
    near(r.beat_f, 0.64, 0.12, "beat F");
    // The harmonic stream finds the notes as well as it does at -2 dB. `pick` waits
    // after a peak, so a plateau gives one event, which raised it from 0.88 to 1.0.
    near(r.harmonic_f, 1.0, 0.05, "harmonic onset F");
}

#[test]
fn drums_and_piano_read_right() {
    let r = drums_and_piano();

    // today: right: 100 bpm, the beats on the drums.
    near(r.chart.tempo.bpm, 100.02, 1.5, "bpm");
    assert_eq!(class(&r, 100.0), metrics::TempoClass::Ok);
    assert!(r.beat_f >= 0.95, "beat F {}", r.beat_f);
    // today: 32 beats, each within 10 ms of the drum hit (the largest offset is 6 ms).
    beats_within(&r, &drums_and_piano_beats(), 0.010);
}

#[test]
fn drums_only_read_right() {
    let r = drums_only();

    // today: right: 120 bpm, every beat found.
    near(r.chart.tempo.bpm, 119.97, 1.5, "bpm");
    assert_eq!(class(&r, 120.0), metrics::TempoClass::Ok);
    assert!(r.beat_f >= 0.95, "beat F {}", r.beat_f);
    // today: 39 beats, each within 10 ms of the drum hit (the largest offset is 8 ms).
    beats_within(&r, &drums_only_beats(), 0.010);
    assert!(r.percussive > 0.1, "percussive {}", r.percussive);
}

#[test]
fn mixed_track_gets_one_tempo_and_one_section() {
    let r = mixed();
    // today: one tempo (99.6 bpm, the drums') for the whole track, so the ambient intro and the
    // rubato bridge are covered with beats (F 0.69 against the true ones), and no section
    // boundary is found.
    near(r.chart.tempo.bpm, 99.55, 3.0, "bpm");
    near(r.beat_f, 0.69, 0.12, "beat F");
    assert_eq!(r.chart.sections.len(), 1);
    assert!(
        r.chart.beats.iter().any(|b| b.t < 4.0),
        "no beat in the ambient intro"
    );
}

/// A piano intro (0 to 15 s) and then the piano with drums (15 to 23.5 s, 100 bpm): drums in 35 %
/// of the song, 24 s long. The intro is the single melodic line of `note_rate_steps` (2 notes a
/// second), which reads as a solo piano (w near 0 on its own). The limit of a song-level drum
/// weight. Returns the read and the time the drums come in.
fn piano_then_drums() -> (Read, f64) {
    let (x, kit, notes) = piano_then_drums_signal();
    let r = read("piano_then_drums", &x, 0.8, &kit, &onsets_of(&notes));
    (r, 15.0)
}

/// The signal of [`piano_then_drums`], its drum hits and its notes.
fn piano_then_drums_signal() -> (Vec<f64>, Vec<f64>, Vec<Note>) {
    let secs = 24.0;
    let mut rng = Lcg(31);
    let mut x = samples(secs);
    let scale = [60., 62., 64., 65., 67., 69., 71., 72.];
    let mut notes: Vec<Note> = vec![];
    let (mut t, mut k) = (0.3, 0usize);
    while t < 14.5 {
        notes.push(Note {
            t,
            midi: scale[(k * 3) % 8],
            vel: 0.3,
            dur: 0.4,
        });
        t += 0.5 + 0.01 * rng.next();
        k += 1;
    }
    let kit: Vec<f64> = (0..14)
        .map(|k| 15.2 + 0.6 * k as f64)
        .filter(|&t| t < secs - 0.5)
        .collect();
    notes.extend(piano_score(&kit, &mut rng, true));
    render(&mut x, &notes, PIANO, &mut rng);
    drums(&mut x, &kit);
    (x, kit, notes)
}

/// The mean of a curve sampled every `hop` seconds over `t0..t1`.
fn curve_mean(curve: &[f64], hop: f64, t0: f64, t1: f64) -> f64 {
    let (a, b) = ((t0 / hop) as usize, ((t1 / hop) as usize).min(curve.len()));
    metrics::mean(&curve[a.min(b)..b]).unwrap_or(0.0)
}

/// How many events of `events` (`[t, strength]`) are in `t0..t1`, per second.
fn rate_in(events: &[[f64; 2]], t0: f64, t1: f64) -> f64 {
    events.iter().filter(|e| e[0] >= t0 && e[0] < t1).count() as f64 / (t1 - t0)
}

/// The signal of `chord_changes`: a quiet repeated note every 0.5 s, and a slow pad whose chord
/// changes every 5 s.
fn chord_signal() -> Vec<f64> {
    let mut rng = Lcg(29);
    let chords: [[f64; 4]; 4] = [
        [48., 60., 64., 67.],
        [45., 57., 60., 64.],
        [41., 57., 60., 65.],
        [43., 55., 59., 62.],
    ];
    let mut pad = vec![];
    for (k, chord) in chords.iter().enumerate() {
        for &m in chord {
            pad.push(Note {
                t: 0.2 + 5.0 * k as f64,
                midi: m,
                vel: 0.2,
                dur: 5.0,
            });
        }
    }
    let texture: Vec<Note> = (0..38)
        .map(|k| Note {
            t: 0.25 + 0.5 * k as f64,
            midi: 84.0,
            vel: 0.08,
            dur: 0.4,
        })
        .collect();
    let mut x = samples(SECS);
    render(&mut x, &pad, PAD, &mut rng);
    render(&mut x, &texture, SOFT_PIANO, &mut rng);
    x
}

/// Chord changes over a steady texture: a quiet repeated note every 0.5 s, and a slow pad whose chord
/// changes every 5 s (the truth: the changes at 5.2, 10.2 and 15.2 s).
fn chord_changes() -> (Read, Vec<f64>) {
    let x = chord_signal();
    let changes = vec![5.2, 10.2, 15.2];
    (read("chord_changes", &x, 0.8, &[], &changes), changes)
}

/// A drum loop at 120 bpm for `secs` s: a kick on beats 1 and 3, a snare on 2 and 4 and hats on
/// the eighths. Peak about 1.
fn drum_loop(x: &mut [f64], rng: &mut Lcg) {
    let beat = 0.5;
    let mut hit = |t0: f64, len: f64, f: &mut dyn FnMut(f64, &mut Lcg) -> f64| {
        let first = (t0 * SR) as usize;
        for i in first..(first + (len * SR) as usize).min(x.len()) {
            x[i] += f(i as f64 / SR - t0, rng);
        }
    };
    for k in 0..((SECS - 1.0) / beat) as usize {
        let t = k as f64 * beat;
        if k % 2 == 0 {
            hit(t, 0.3, &mut |u, _| {
                (-u / 0.08).exp() * (TAU * (60.0 + 80.0 * (-u / 0.03).exp()) * u).sin()
            });
        } else {
            hit(t, 0.25, &mut |u, r| {
                (-u / 0.06).exp() * (0.6 * r.next() * 2.0 + 0.5 * (TAU * 190.0 * u).sin())
            });
        }
        for e in 0..2 {
            hit(t + e as f64 * beat / 2.0, 0.05, &mut |u, r| {
                0.3 * (-u / 0.01).exp() * r.next() * 2.0
            });
        }
    }
}

/// `chord_changes` with a drum loop under it.
fn chords_with_drums() -> (Read, Vec<f64>) {
    let mut x = chord_signal();
    let mut rng = Lcg(43);
    drum_loop(&mut x, &mut rng);
    let changes = vec![5.2, 10.2, 15.2];
    (read("chords_with_drums", &x, 0.8, &[], &changes), changes)
}

/// Note-rate steps: a single melodic line of piano notes, 2 a second for 7 s, 6 a second for 7 s, then
/// 3 a second for 5 s; the pitches wander over a scale.
fn note_rate_steps() -> (Read, Vec<f64>) {
    let mut rng = Lcg(31);
    let scale = [60., 62., 64., 65., 67., 69., 71., 72.];
    let mut notes = vec![];
    let (mut t, mut k) = (0.3, 0usize);
    while t < SECS - 1.0 {
        let rate = if t < 7.0 {
            2.0
        } else if t < 14.0 {
            6.0
        } else {
            3.0
        };
        notes.push(Note {
            t,
            midi: scale[(k * 3) % 8],
            vel: 0.3,
            dur: 0.8 / rate,
        });
        t += 1.0 / rate + 0.01 * rng.next();
        k += 1;
    }
    let mut x = samples(SECS);
    render(&mut x, &notes, PIANO, &mut rng);
    let onsets = onsets_of(&notes);
    (read("note_rate_steps", &x, 0.8, &[], &onsets), onsets)
}

/// A crescendo of 20 dB over 10 s (then held): the same quiet two-notes-a-second piano line, scaled by a
/// gain that rises from -20 dB at 0 s to 0 dB at 10 s.
fn loudness_ramp() -> Read {
    let mut rng = Lcg(37);
    let notes: Vec<Note> = (0..38)
        .map(|k| Note {
            t: 0.25 + 0.5 * k as f64,
            midi: [64., 67., 72., 69.][k % 4],
            vel: 0.3,
            dur: 0.6,
        })
        .collect();
    let mut x = samples(SECS);
    render(&mut x, &notes, PIANO, &mut rng);
    for (i, v) in x.iter_mut().enumerate() {
        let t = i as f64 / SR;
        *v *= db(-20.0 * (1.0 - (t / 10.0).min(1.0)));
    }
    read("loudness_ramp", &x, 0.8, &[], &onsets_of(&notes))
}

#[test]
fn chord_changes_have_no_boundary_at_the_changes() {
    let (r, changes) = chord_changes();
    // Today there is no harmonic-change curve. The only structure the chart has is `sections`: it
    // finds one boundary, at 11.3 s, which is none of the true changes (5.2, 10.2, 15.2 s), and
    // the lead is the harmonic stream from 0.75 s on. The `harmonic_change` curve is tested in
    // `the_harmonic_change_peaks_at_each_chord_change`.
    assert_eq!(r.chart.sections.len(), 2, "{:?}", r.chart.sections);
    let boundary = r.chart.sections[1].start;
    near(boundary, 11.25, 1.0, "section boundary");
    assert!(
        changes.iter().all(|&c| (boundary - c).abs() > 0.5),
        "boundary {boundary}"
    );
    assert_eq!(
        r.chart.lead.last().and_then(|l| l.stream.as_deref()),
        Some("harmonic")
    );
}

#[test]
fn note_rate_steps_show_in_the_streams_and_copy_into_every_stream() {
    let (r, _) = note_rate_steps();
    let s = &r.chart.streams;
    // Today the harmonic stream follows the note rate (2, 6, 3 a second: it reads 2.0, 5.9, 2.5 in
    // the three parts, the last of which is 5 s of notes in 6 s), which is right. The rate is the
    // only thing the chart has of it: the `note_density` curve is tested in
    // `the_note_density_follows_the_note_rate`.
    near(
        rate_in(&s.harmonic.events, 0.0, 7.0),
        2.0,
        0.4,
        "harmonic events/s, 0-7 s",
    );
    near(
        rate_in(&s.harmonic.events, 7.0, 14.0),
        5.86,
        0.8,
        "harmonic events/s, 7-14 s",
    );
    near(
        rate_in(&s.harmonic.events, 14.0, 20.0),
        2.5,
        0.5,
        "harmonic events/s, 14-20 s",
    );
    // A single piano line reads as no drums (w 0), so its events are not in the low,
    // mid and high streams any more (they were the same events as the harmonic stream's: phantom
    // drums). The mid ones moved into the harmonic stream, which keeps its rate above.
    assert!(r.chart.drum_weight < 0.1, "w {}", r.chart.drum_weight);
    for (a, b) in [(0.0, 7.0), (7.0, 14.0), (14.0, 20.0)] {
        for (name, st) in [("low", &s.low), ("mid", &s.mid), ("high", &s.high)] {
            near(
                rate_in(&st.events, a, b),
                0.0,
                0.1,
                &format!("{name} events/s, {a}-{b} s"),
            );
        }
    }
    assert_eq!(r.chart.sections.len(), 1);
}

#[test]
fn loudness_ramp_shows_in_the_loudness_curve_only() {
    let r = loudness_ramp();
    let (l, hop) = (&r.chart.curves.loudness, r.chart.curves.hop);
    // Today the loudness curve (0 to 1, relative to the song) rises with the crescendo and is flat
    // after it; nothing else notices (one section, no beat-level change). The `swell` curve is
    // tested in `the_swell_reads_the_crescendo_and_is_flat_after_it`.
    for (a, b, want) in [
        (0.0, 2.0, 0.095),
        (4.0, 6.0, 0.43),
        (8.0, 10.0, 0.77),
        (12.0, 14.0, 0.857),
        (17.0, 19.0, 0.858),
    ] {
        near(
            curve_mean(l, hop, a, b),
            want,
            0.1,
            &format!("loudness {a}-{b} s"),
        );
    }
    assert_eq!(r.chart.sections.len(), 1, "{:?}", r.chart.sections);
}

#[test]
fn drum_weight_is_one_for_drums_and_zero_for_a_solo_piano() {
    // The song's drum weight: the drum kit, alone and with a piano, reads 1; a single
    // piano line (no percussive part) reads 0.
    for (name, r) in [
        ("drums only", drums_only()),
        ("drums and piano", drums_and_piano()),
    ] {
        assert!(
            r.chart.drum_weight >= 0.95,
            "{name}: {}",
            r.chart.drum_weight
        );
    }
    let (r, _) = note_rate_steps();
    assert_eq!(r.chart.drum_weight, 0.0);
}

#[test]
fn drum_weight_reads_one_on_the_dry_pianos_and_the_pad() {
    // today: a known limit of the measure: the hammer noise of the dry synthetic piano
    // and the pad's noise floor read as drums (m 0.095 to 0.138), so the weight is 1 and the
    // phantom drums stay. Real recordings (ASAP, SMD) read about 0.
    for (name, r) in [
        ("piano 60", metered_piano(60.0)),
        ("piano 72", metered_piano(72.0)),
        ("waltz 72", waltz_piano(72.0)),
        ("pad", pad_with_noise_floor(-50.0)),
    ] {
        assert!(
            r.chart.drum_weight >= 0.95,
            "{name}: {}",
            r.chart.drum_weight
        );
    }
}

#[test]
fn a_piano_intro_then_drums_gets_one_weight_for_the_whole_song() {
    // Reported: the weight is per song, so the drums of the end are weighted as the intro is. The rates are per second of the section.
    let (r, _) = piano_then_drums();
    let s = &r.chart.streams;
    let report = |name: &str, t0: f64, t1: f64| {
        println!(
            "piano_then_drums {name} ({t0}..{t1} s): w {} | ev/s low {:.2} mid {:.2} high {:.2}",
            r.chart.drum_weight,
            rate_in(&s.low.events, t0, t1),
            rate_in(&s.mid.events, t0, t1),
            rate_in(&s.high.events, t0, t1),
        );
    };
    report("intro", 0.0, 15.0);
    report("drums", 15.0, 23.5);
    // The song's weight is the intro's (the median over the song's low-stream events), so w is
    // near 0; but the drum section's own events give it a local weight (the larger of the two).
    assert!(r.chart.drum_weight < 0.1, "w {}", r.chart.drum_weight);
    // Without the weight (a step at 0: w = 1) the streams are as `pick` makes them.
    let (x, _, _) = piano_then_drums_signal();
    let before = analyze_with(
        &finish(&x, 0.8),
        &Params {
            drum_a: 0.0,
            drum_b: 0.0,
            ..Params::default()
        },
    )
    .expect("analysis");
    let count = |c: &Chart, t0: f64, t1: f64| {
        let st = &c.streams;
        [&st.low, &st.mid, &st.high]
            .map(|s| s.events.iter().filter(|e| e[0] >= t0 && e[0] < t1).count())
            .iter()
            .sum::<usize>()
    };
    let (intro_before, intro_after) = (count(&before, 0.0, 15.0), count(&r.chart, 0.0, 15.0));
    let (drums_before, drums_after) = (count(&before, 15.0, 24.0), count(&r.chart, 15.0, 24.0));
    println!(
        "piano_then_drums low+mid+high: intro {intro_before} -> {intro_after}, drums {drums_before} -> {drums_after}"
    );
    assert!(
        intro_before >= 10,
        "the intro has events today: {intro_before}"
    );
    assert!(
        intro_after * 10 <= intro_before,
        "the intro keeps {intro_after} of {intro_before}"
    );
    assert_eq!(
        drums_after, drums_before,
        "the drum section keeps its events"
    );
}

#[test]
fn a_song_with_weight_one_keeps_its_streams_exactly() {
    // w_song = 1: the code path leaves every stream as `pick` made it.
    let (x, _, _) = piano_then_drums_signal();
    let samples = finish(&x, 0.8);
    let a = analyze_with(
        &samples,
        &Params {
            drum_a: 0.0,
            drum_b: 0.0,
            ..Params::default()
        },
    )
    .expect("analysis");
    // A window and a merge gap that would change anything do nothing at w = 1.
    let b = analyze_with(
        &samples,
        &Params {
            drum_a: 0.0,
            drum_b: 0.0,
            drum_window: 1.0,
            drum_merge: 0.5,
            ..Params::default()
        },
    )
    .expect("analysis");
    assert_eq!(a.drum_weight, 1.0);
    assert_eq!(
        serde_json::to_string(&a.streams).unwrap(),
        serde_json::to_string(&b.streams).unwrap()
    );
}

// ---- the beat-free curves ----------------------------------------------------------

/// The peaks of the harmonic change `xi` (every `hop` s) by this rule:
/// the local maxima over +-0.5 s (a plateau of equal values is one peak, at its first frame: the same rule as librosa's `peak_pick` wait, and the curves are rounded to 3 decimals, so two adjacent frames can be equal) that are at least half the largest value in `1 s ..= duration -
/// 1 s`, looked for in that same range (the entry from silence is left out).
fn hcdf_peaks(xi: &[f64], hop: f64, duration: f64) -> Vec<f64> {
    let (a, b) = (
        (1.0 / hop).ceil() as usize,
        ((duration - 1.0) / hop) as usize,
    );
    let b = b.min(xi.len() - 1);
    let top = xi[a..=b].iter().fold(0.0f64, |m, &v| m.max(v));
    let reach = (0.5 / hop).round() as usize;
    (a..=b)
        .filter(|&i| {
            // A plateau of equal values is one peak, at its first frame.
            let lo = i.saturating_sub(reach);
            xi[i] > 0.0
                && xi[i] >= 0.5 * top
                && xi[lo..i].iter().all(|&v| v < xi[i])
                && xi[i + 1..(i + reach + 1).min(xi.len())]
                    .iter()
                    .all(|&v| v <= xi[i])
        })
        .map(|i| i as f64 * hop)
        .collect()
}

/// How many of `peaks` are within 0.5 s of a change, and how many changes have a peak within 0.5 s.
fn peak_scores(peaks: &[f64], changes: &[f64]) -> (f64, f64) {
    let hit = |c: f64| peaks.iter().any(|&p| (p - c).abs() <= 0.5);
    let precision = peaks
        .iter()
        .filter(|&&p| changes.iter().any(|&c| (p - c).abs() <= 0.5))
        .count();
    let recall = changes.iter().filter(|&&c| hit(c)).count();
    (
        precision as f64 / peaks.len().max(1) as f64,
        recall as f64 / changes.len() as f64,
    )
}

#[test]
fn the_harmonic_change_peaks_at_each_chord_change() {
    // Truth: the chord changes at 5.2, 10.2 and 15.2 s. Acceptance: all
    // three found within 0.5 s, and no other peak.
    let (r, changes) = chord_changes();
    let peaks = hcdf_peaks(
        &r.chart.curves.harmonic_change,
        r.chart.curves.hop,
        r.chart.duration,
    );
    // The peaks come 0.1 to 0.3 s after the true changes (the pad fades in over about a second); the
    // +-0.5 s tolerance is the design's and stays.
    println!("chord_changes peaks {peaks:?}");
    let (precision, recall) = peak_scores(&peaks, &changes);
    assert_eq!((precision, recall), (1.0, 1.0), "peaks {peaks:?}");
    assert_eq!(peaks.len(), 3, "peaks {peaks:?}");
}

#[test]
fn the_harmonic_change_survives_a_drum_loop() {
    // The same chords with a drum loop (kick on 1 and 3, snare on 2 and 4, hats on eighths, 120
    // bpm). The chroma is of the full mix; acceptance: precision and recall of at least 0.8.
    let (r, changes) = chords_with_drums();
    let peaks = hcdf_peaks(
        &r.chart.curves.harmonic_change,
        r.chart.curves.hop,
        r.chart.duration,
    );
    println!("chords_with_drums peaks {peaks:?}");
    let (precision, recall) = peak_scores(&peaks, &changes);
    assert!(
        precision >= 0.8 && recall >= 0.8,
        "P {precision} R {recall}, peaks {peaks:?}"
    );
}

#[test]
fn the_note_density_follows_the_note_rate() {
    // Truth: 2 notes a second to 7 s, 6 to 14 s, then 3 (the notes stop at 19 s). Acceptance:
    // within 20 % of the rate in the middle of each step.
    let (r, _) = note_rate_steps();
    let (d, hop) = (&r.chart.curves.note_density, r.chart.curves.hop);
    for (a, b, rate) in [(2.5, 5.5, 2.0), (9.5, 12.5, 6.0), (15.5, 17.5, 3.0)] {
        let got = curve_mean(d, hop, a, b);
        println!("note_density {a}-{b} s: {got:.3} (truth {rate})");
        near(got, rate, 0.2 * rate, &format!("note density {a}-{b} s"));
    }
}

#[test]
fn the_swell_reads_the_crescendo_and_is_flat_after_it() {
    // The gain rises 20 dB over 10 s (`-20 * (1 - t / 10)` dB): 2 LU per second, and the K-weighted
    // short-term loudness of a signal scaled by a gain moves by the gain's dB. Acceptance: in
    // 3.5-6.5 s the mean swell is within 15 % of 2 and every value is above 0; in 13.5-16 s (past
    // the ramp's 10 s plus the 3 s window, and the centred support of 6 s still inside the song)
    // the 95th percentile of the swell's size is at most 0.2.
    let r = loudness_ramp();
    let (s, hop) = (&r.chart.curves.swell, r.chart.curves.hop);
    let slice = |a: f64, b: f64| s[(a / hop) as usize..(b / hop) as usize].to_vec();
    let rising = slice(3.5, 6.5);
    let mean = metrics::mean(&rising).unwrap();
    println!(
        "swell 3.5-6.5 s mean {mean:.3}, min {:.3}",
        rising.iter().fold(f64::MAX, |m, &v| m.min(v))
    );
    near(mean, 2.0, 0.3, "mean swell 3.5-6.5 s");
    assert!(rising.iter().all(|&v| v > 0.0), "{rising:?}");
    let mut flat: Vec<f64> = slice(13.5, 16.0).iter().map(|v| v.abs()).collect();
    flat.sort_by(f64::total_cmp);
    let p95 = flat[((flat.len() - 1) as f64 * 0.95).round() as usize];
    println!("swell 13.5-16 s p95 |swell| {p95:.3}");
    assert!(p95 <= 0.2, "p95 {p95}");
}

/// Pink noise (Paul Kellet's refined filter on white noise), peak scaled to `peak`.
fn pink(seconds: f64, peak: f64, rng: &mut Lcg) -> Vec<f64> {
    let (mut b0, mut b1, mut b2, mut b3, mut b4, mut b5, mut b6) =
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut x: Vec<f64> = (0..(seconds * SR) as usize)
        .map(|_| {
            let w = rng.next() * 2.0;
            b0 = 0.99886 * b0 + w * 0.0555179;
            b1 = 0.99332 * b1 + w * 0.0750759;
            b2 = 0.96900 * b2 + w * 0.1538520;
            b3 = 0.86650 * b3 + w * 0.3104856;
            b4 = 0.55000 * b4 + w * 0.5329522;
            b5 = -0.7616 * b5 - w * 0.0168980;
            let out = b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362;
            b6 = w * 0.115926;
            out
        })
        .collect();
    let top = x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    x.iter_mut().for_each(|v| *v *= peak / top);
    x
}

#[test]
fn a_20_db_step_is_a_20_lu_range() {
    // Truth: 10 s of pink noise at -20 dB, then 10 s of the same noise 20 dB louder: LRA 20 LU.
    // Acceptance: 20 +- 1.
    let mut rng = Lcg(53);
    let mut x = pink(20.0, 0.9, &mut rng);
    for v in &mut x[..(10.0 * SR) as usize] {
        *v *= db(-20.0);
    }
    let chart = chart_analyzer::analyze(&finish(&x, 0.9));
    println!("two_levels lra {}", chart.lra);
    near(chart.lra, 20.0, 1.0, "two_levels LRA");
}

#[test]
fn every_new_value_is_finite_with_digital_silence_around_the_sound() {
    // 3 s of digital silence, a piano line, 3 s of digital silence; and silence alone.
    let mut rng = Lcg(59);
    let notes: Vec<Note> = (0..10)
        .map(|k| Note {
            t: 3.2 + 0.5 * k as f64,
            midi: [60., 64., 67., 72.][k % 4],
            vel: 0.3,
            dur: 0.4,
        })
        .collect();
    let mut x = samples(11.0);
    render(&mut x, &notes, PIANO, &mut rng);
    let sound = chart_analyzer::analyze(&finish(&x, 0.8));
    let silent = chart_analyzer::analyze(&vec![0.0f32; (4.0 * SR) as usize]);
    for (name, c) in [("with sound", &sound), ("silent", &silent)] {
        let k = &c.curves;
        for (curve, v) in [
            ("harmonic_change", &k.harmonic_change),
            ("note_density", &k.note_density),
            ("swell", &k.swell),
            ("drum_weight", &k.drum_weight),
        ] {
            assert_eq!(
                v.len(),
                k.loudness.len(),
                "{name} {curve} has a value per frame"
            );
            assert!(v.iter().all(|x| x.is_finite()), "{name} {curve}");
        }
        assert!(c.lra.is_finite() && c.lra >= 0.0, "{name} lra {}", c.lra);
    }
    // Nothing above the floor in digital silence: no swell, no range.
    assert!(silent.curves.swell.iter().all(|&v| v == 0.0));
    assert_eq!(silent.lra, 0.0);
    assert!(silent.curves.note_density.iter().all(|&v| v == 0.0));
    // Digital silence has no tonal centroid, so no harmonic change at all.
    assert!(silent.curves.harmonic_change.iter().all(|&v| v == 0.0));
}

#[test]
fn a_chart_with_a_tempo_has_a_tempo_confidence_of_at_least_the_minimum_pulse() {
    // The invariant after C3: `bpm > 0` implies `tempo.confidence >= min_pulse`, whichever grid
    // (the fast one or the slow one) the chart ships.
    let min_pulse = Params::default().min_pulse;
    let mut with_a_tempo = 0;
    for r in [
        metered_piano(60.0),
        metered_piano(72.0),
        metered_piano(96.0),
        waltz_piano(72.0),
        drums_only(),
        drums_and_piano(),
        mixed(),
    ] {
        let t = &r.chart.tempo;
        if t.bpm > 0.0 {
            with_a_tempo += 1;
            assert!(
                t.confidence >= min_pulse,
                "bpm {} confidence {}",
                t.bpm,
                t.confidence
            );
        }
    }
    assert!(with_a_tempo >= 3, "only {with_a_tempo} songs have a tempo");
}
