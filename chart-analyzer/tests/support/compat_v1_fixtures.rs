//! The synthetic clips of the `compat_v1` parity oracle, and the helpers its golden files use.
//!
//! The clips are made with `f64` sines and exponentials and a small linear congruential
//! generator, then rounded to `f32`. The golden numbers were recorded from `origin/master`
//! `2527a29d3` (see `tests/data/compat_v1/README.md`), so this file must not change: a changed
//! clip is a changed oracle.
#![allow(dead_code)]

use std::f64::consts::TAU;

pub const SR: f64 = 22050.0;

/// The samples of the clip that is exactly one fine frame short of the tempo window: 800 fine
/// frames, the song `compat_v1` must still treat as too short for a tempo.
pub const SAMPLES_800_FRAMES: usize = 175_999;
/// The samples of the clip with exactly 801 fine frames, `tempo_window()`: the shortest song that
/// has a tempo.
pub const SAMPLES_801_FRAMES: usize = 176_000;

/// The sizes of the pushes of the streaming clip, repeated in turn.
pub const CHUNKS: [usize; 6] = [137, 1024, 5000, 1103, 3, 4096];

pub struct Clip {
    pub name: &'static str,
    pub pcm: Vec<f32>,
}

/// A small linear congruential generator in `-0.5..0.5`, so that the clips are the same every run.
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
    attack: f64,
    hammer: f64,
    partials: usize,
    decay: f64,
}

const PIANO: Tone = Tone {
    attack: 0.0,
    hammer: 0.25,
    partials: 12,
    decay: 1.2,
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

/// A chord progression (I-vi-IV-V in C) with a melody: a bass held through each bar, a chord on
/// beats 1 and 3, and a melody note on each beat and one between beats.
fn piano_score(beats: &[f64], rng: &mut Lcg) -> Vec<Note> {
    let per_bar = 4;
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
        if pos == 0 || pos == 2 {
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
        let m2 = scale[(k * 3 + bar + 2) % 8];
        notes.push(Note {
            t: bt + ibi / 2.0,
            midi: m2,
            vel: 0.25 * (0.85 + 0.3 * (rng.next() + 0.5)),
            dur: ibi / 2.0,
        });
    }
    notes
}

/// The samples, scaled so that the peak is `peak` (a linear level, 1 is full scale).
fn finish(x: &[f64], peak: f64) -> Vec<f32> {
    let top = x.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(1e-9);
    x.iter().map(|v| (peak * v / top) as f32).collect()
}

/// Evenly spaced beats from `t0`, `ibi` apart, ending before `secs - 1`.
fn grid(t0: f64, ibi: f64, secs: f64) -> Vec<f64> {
    (0..((secs - 1.0 - t0) / ibi) as usize)
        .map(|k| t0 + ibi * k as f64)
        .collect()
}

/// (a) A 15 s drum and harmony clip at 120 bpm: a kick on every beat and a piano on the beats.
pub fn drums_and_harmony_120() -> Vec<f32> {
    let secs = 15.0;
    let beats = grid(0.25, 0.5, secs);
    let mut rng = Lcg(7);
    let mut x = vec![0.0; (secs * SR) as usize];
    let notes = piano_score(&beats, &mut rng);
    render(&mut x, &notes, PIANO, &mut rng);
    drums(&mut x, &beats);
    finish(&x, 0.8)
}

/// A piano of `secs` seconds at `bpm` with eighth notes in the melody and no drums, made with the
/// `hammer` noise level and `attack` time constant (s) of the tone.
pub fn piano_clip(secs: f64, bpm: f64, seed: u32, hammer: f64, attack: f64) -> Vec<f32> {
    let beats = grid(0.5, 60.0 / bpm, secs);
    let mut rng = Lcg(seed);
    let mut x = vec![0.0; (secs * SR) as usize];
    let notes = piano_score(&beats, &mut rng);
    let tone = Tone {
        hammer,
        attack,
        ..PIANO
    };
    render(&mut x, &notes, tone, &mut rng);
    finish(&x, 0.8)
}

/// (b) A 20 s soft piano (no hammer noise, a slow attack) at 60 bpm with eighth notes and no
/// drums: its drum weight is 0, the legacy tempo reads it at double (about 120), and the modern
/// slow grid (C3) reads it at 60.
pub fn soft_piano_60() -> Vec<f32> {
    piano_clip(20.0, 60.0, 11, 0.0, 0.025)
}

/// All clips of the oracle: (a), (b), and (c) at 800 and 801 fine frames. (d), the awkward push
/// chunks of `CHUNKS`, reuses (a).
pub fn clips() -> Vec<Clip> {
    let a = drums_and_harmony_120();
    vec![
        Clip {
            name: "a_drums_harmony_120",
            pcm: a.clone(),
        },
        Clip {
            name: "b_soft_piano_60_slow_grid",
            pcm: soft_piano_60(),
        },
        Clip {
            name: "c_800_frames",
            pcm: a[..SAMPLES_800_FRAMES].to_vec(),
        },
        Clip {
            name: "c_801_frames",
            pcm: a[..SAMPLES_801_FRAMES].to_vec(),
        },
    ]
}

/// A fixed, plausible `rune_61` for the 285-D oracle, made by integer arithmetic only.
pub fn rune_61() -> [f32; 61] {
    let mut v = [0.0f32; 61];
    for (i, x) in v.iter_mut().enumerate() {
        *x = ((i * 37 + 11) % 101) as f32 / 101.0;
    }
    v
}

/// The FNV-1a hash of the bit patterns of the `f32` rows: equal hashes are bitwise equal values.
pub fn fnv_rows(rows: &[Vec<f32>]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for row in rows {
        for v in row {
            for b in v.to_bits().to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x100000001b3);
            }
        }
    }
    h
}

/// Per row, the sum of squares in `f64`.
pub fn row_sumsq(rows: &[Vec<f32>]) -> Vec<f64> {
    rows.iter()
        .map(|r| r.iter().map(|&v| f64::from(v) * f64::from(v)).sum())
        .collect()
}
