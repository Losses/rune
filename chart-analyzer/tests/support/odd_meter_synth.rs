//! Synthetic drum-and-harmony songs in a given meter, for the odd and changing meter tests of
//! `chart-analyzer` and of the visualizer's offline clock harness. Every song is made of bars; a bar
//! has a length in quarter notes and a pattern of hits at offsets in quarter notes, so that the
//! truth (every beat, every downbeat, every meter change, the quarter-note tempo) is known by
//! construction. Kick, snare, a hi-hat and a bass-and-chord that changes with every bar are made
//! of sines and a little noise, as in `synthetic_genres.rs`.
#![allow(dead_code)]

use std::f64::consts::TAU;

pub const SR: f64 = 22050.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Inst {
    Kick,
    Snare,
    Hat,
    Tom,
}

/// One bar's hits: `(offset in quarter notes, instrument, level)`.
pub type Hits = Vec<(f64, Inst, f64)>;

/// A meter as the analysis names it: `num / den`, the beats of one bar and a beat's length in
/// quarter notes (`beat_q = (num, den)`: 1/1, 1/2 or 3/2).
#[derive(Clone, Debug, PartialEq)]
pub struct MeterSpec {
    pub num: u32,
    pub den: u32,
    pub beats_per_bar: u32,
    pub beat_q: (u32, u32),
}

pub fn meter(num: u32, den: u32) -> MeterSpec {
    let (beats_per_bar, beat_q) = match (num, den) {
        (5, 8) | (7, 8) => (num, (1, 2)),
        (6, 8) => (2, (3, 2)),
        (9, 8) => (3, (3, 2)),
        (12, 8) => (4, (3, 2)),
        (n, 4) => (n, (1, 1)),
        other => panic!("no such meter {other:?}"),
    };
    MeterSpec {
        num,
        den,
        beats_per_bar,
        beat_q,
    }
}

impl MeterSpec {
    /// The bar's length in quarter notes.
    pub fn bar_quarters(&self) -> f64 {
        4.0 * f64::from(self.num) / f64::from(self.den)
    }
    /// One beat's length in quarter notes.
    pub fn beat_quarters(&self) -> f64 {
        f64::from(self.beat_q.0) / f64::from(self.beat_q.1)
    }
}

/// The hits of a bar of `m` in the way a drummer would play it: the kick on 1 and the strong
/// beats, the snare on the others, a hat on every eighth note (every triplet eighth in a compound
/// meter).
pub fn rock(m: &MeterSpec) -> Hits {
    let mut h: Hits = vec![];
    // Group sizes in beats of a bar (a 3+2 for 5/4, 4+3 for 7/4, 2+2+3 for 7/8, 2+3 for 5/8).
    let groups: &[u32] = match (m.num, m.den) {
        (2, 4) => &[1, 1],
        (3, 4) => &[1, 1, 1],
        (4, 4) => &[2, 2],
        (5, 4) => &[3, 2],
        (7, 4) => &[4, 3],
        (5, 8) => &[2, 3],
        (7, 8) => &[2, 2, 3],
        (6, 8) => &[1, 1],
        (9, 8) => &[1, 1, 1],
        (12, 8) => &[2, 2],
        _ => unreachable!(),
    };
    let bq = m.beat_quarters();
    let mut beat = 0.0;
    for (g, &size) in groups.iter().enumerate() {
        let t = beat * bq;
        h.push((t, if g == 0 { Inst::Kick } else { Inst::Snare }, 1.0));
        // A kick on the second half of a long group, so that the backbeat has a bass under it.
        if size >= 4 {
            h.push((t + 2.0 * bq, Inst::Kick, 0.7));
        }
        beat += f64::from(size);
    }
    let sub = if m.den == 8 && m.beat_q == (3, 2) {
        bq / 3.0
    } else {
        0.5
    };
    let mut t = 0.0;
    while t < m.bar_quarters() - 1e-9 {
        h.push((t, Inst::Hat, 0.25));
        t += sub;
    }
    h
}

/// One stretch of a song: `bars` bars of `meter`, hits per `pattern` (default: [`rock`]).
#[derive(Clone)]
pub struct Stretch {
    pub meter: MeterSpec,
    pub bars: usize,
    pub pattern: Option<Hits>,
}

pub fn stretch(num: u32, den: u32, bars: usize) -> Stretch {
    Stretch {
        meter: meter(num, den),
        bars,
        pattern: None,
    }
}

pub fn stretch_with(num: u32, den: u32, bars: usize, pattern: Hits) -> Stretch {
    Stretch {
        meter: meter(num, den),
        bars,
        pattern: Some(pattern),
    }
}

/// What the song is: stretches in order, the quarter-note tempo, an optional pickup (quarter
/// notes of the first bar's end played before the first downbeat, with the beat's hits only), and
/// the seed of the noise.
#[derive(Clone)]
pub struct Song {
    pub stretches: Vec<Stretch>,
    pub quarter_bpm: f64,
    pub pickup_quarters: f64,
    pub seed: u32,
}

pub fn song(stretches: Vec<Stretch>, quarter_bpm: f64) -> Song {
    Song {
        stretches,
        quarter_bpm,
        pickup_quarters: 0.0,
        seed: 7,
    }
}

/// What is true of a song.
#[derive(Clone, Debug)]
pub struct Truth {
    pub duration: f64,
    pub quarter_bpm: f64,
    /// The time of each downbeat.
    pub downbeats: Vec<f64>,
    /// Every beat (at the beat of its stretch's meter) as `(time, stretch index, position in bar)`.
    pub beats: Vec<(f64, usize, u32)>,
    /// The time at which each stretch starts (the first at 0, or at the end of the pickup).
    pub starts: Vec<f64>,
    pub meters: Vec<MeterSpec>,
}

struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f64 / (1u32 << 24) as f64 - 0.5
    }
}

fn hit(x: &mut [f64], at: f64, inst: Inst, level: f64, rng: &mut Lcg) {
    let first = (at * SR).round() as usize;
    let (len, decay) = match inst {
        Inst::Kick => (0.25, 0.06),
        Inst::Snare => (0.2, 0.05),
        Inst::Hat => (0.06, 0.012),
        Inst::Tom => (0.3, 0.09),
    };
    let mut prev = 0.0;
    for i in 0..(len * SR) as usize {
        let Some(v) = x.get_mut(first + i) else { break };
        let t = i as f64 / SR;
        let env = (-t / decay).exp();
        let w = rng.next();
        let tone = match inst {
            Inst::Kick => (TAU * (60.0 + 90.0 * (-t / 0.02).exp()) * t).sin(),
            Inst::Snare => 0.5 * (TAU * 190.0 * t).sin() + 0.9 * w,
            Inst::Hat => {
                let hp = w - prev;
                prev = w;
                hp
            }
            Inst::Tom => (TAU * 120.0 * t).sin(),
        };
        *v += 0.5 * level * env * tone;
    }
}

fn chord(x: &mut [f64], at: f64, dur: f64, root: f64, vel: f64) {
    let first = (at * SR) as usize;
    let len = ((dur + 0.2) * SR) as usize;
    for (k, &(semi, amp)) in [(0.0, 1.0), (4.0, 0.6), (7.0, 0.6), (-24.0, 1.4)]
        .iter()
        .enumerate()
    {
        let f0 = 440.0 * 2f64.powf((root + semi - 69.0) / 12.0);
        for h in 1..=3 {
            let f = f0 * h as f64;
            let a = vel * amp / (h as f64 * 3.0);
            for i in 0..len {
                let Some(v) = x.get_mut(first + i) else { break };
                let t = i as f64 / SR;
                let rel = if t > dur {
                    (-(t - dur) / 0.06).exp()
                } else {
                    1.0
                };
                *v += a * rel * (-0.5 * t).exp() * (TAU * f * t + k as f64).sin();
            }
        }
    }
}

/// The samples of the song (22050 Hz, mono, peak 0.9) and what is true of them.
pub fn render(s: &Song) -> (Vec<f32>, Truth) {
    let q = 60.0 / s.quarter_bpm;
    let lead = s.pickup_quarters * q;
    let mut rng = Lcg(s.seed);
    let total_q: f64 = s
        .stretches
        .iter()
        .map(|t| t.meter.bar_quarters() * t.bars as f64)
        .sum();
    let duration = lead + total_q * q;
    let mut x = vec![0.0; (duration * SR) as usize + (0.5 * SR) as usize];
    let roots = [48.0, 45.0, 41.0, 43.0, 50.0, 47.0];
    let mut truth = Truth {
        duration,
        quarter_bpm: s.quarter_bpm,
        downbeats: vec![],
        beats: vec![],
        starts: vec![],
        meters: vec![],
    };
    let mut at_q = 0.0;
    let mut bar_no = 0usize;
    for (si, st) in s.stretches.iter().enumerate() {
        let pattern = st.pattern.clone().unwrap_or_else(|| rock(&st.meter));
        let bar_q = st.meter.bar_quarters();
        truth.starts.push(lead + at_q * q);
        truth.meters.push(st.meter.clone());
        for _ in 0..st.bars {
            let t0 = lead + at_q * q;
            truth.downbeats.push(t0);
            for b in 0..st.meter.beats_per_bar {
                truth
                    .beats
                    .push((t0 + f64::from(b) * st.meter.beat_quarters() * q, si, b));
            }
            // The pickup: the tail of the bar before the first one has its beats' hits.
            if bar_no == 0 && s.pickup_quarters > 0.0 {
                for &(off, inst, lev) in &pattern {
                    let o = off - bar_q;
                    if o >= -s.pickup_quarters - 1e-9 && o < -1e-9 {
                        hit(&mut x, t0 + o * q, inst, lev, &mut rng);
                    }
                }
                // Beats of the pickup: truth beats before the downbeat.
                let bq = st.meter.beat_quarters();
                let n = (s.pickup_quarters / bq).round() as i32;
                for k in (1..=n).rev() {
                    let pos = st.meter.beats_per_bar as i32 - k;
                    if pos >= 0 {
                        truth
                            .beats
                            .insert(0, (t0 - f64::from(k) * bq * q, si, pos as u32));
                    }
                }
            }
            for &(off, inst, lev) in &pattern {
                hit(&mut x, t0 + off * q, inst, lev, &mut rng);
            }
            chord(
                &mut x,
                t0,
                bar_q * q,
                roots[bar_no % roots.len()] + 12.0,
                0.35,
            );
            at_q += bar_q;
            bar_no += 1;
        }
    }
    let top = x.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(1e-9);
    let pcm = x.iter().map(|v| (0.9 * v / top) as f32).collect();
    truth.beats.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    (pcm, truth)
}
