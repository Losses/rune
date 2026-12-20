//! The check of the beat segments of an `AnalysisBundle` (`motion.meter_segments`) through the
//! real chart: the bundle of the odd-meter analysis goes to `visualizer::Chart::from_bundle`, over the
//! version 4 wire (`encode`, `decode`), and `Chart::at` is what the scenes read. The contract of
//! `architecture-v3.md` section 3 it is held to:
//!
//! - the scene clock (`ChartState::beat`) is the accumulated *quarter* phase: each beat adds its
//!   own length in quarter notes (1 for a quarter-note beat, 1/2 for the eighth-note beat of 5/8
//!   and 7/8, 3/2 for the dotted-quarter beat of 6/8, 9/8 and 12/8), so a steady 7/8 at 120
//!   quarter notes a minute runs at 2 quarters a second and never fights four eighth-note ticks;
//! - the tempo around a time is the sum of the quarter notes of the beats around it over the time
//!   they took: 120 across 4/4 into 7/8, in 9/8 and in 12/8;
//! - the bar and the beat in it are the segment's own grid: `Beat.bar` and `Beat.pos` over the
//!   beats per bar of the segment the beat is in (`ChartState::bar`, `ChartState::beats_per_bar`).
//!
//! A forward walk over the bundle's beats, which looks up nothing, is the independent reference
//! for the seeks. The scene clock and the inspector over the same chart are held to the same
//! numbers in the crate's own tests (`scene::inputs`).

#[path = "../../chart-analyzer/tests/support/odd_meter_synth.rs"]
mod synth;

use chart_analyzer::Params;
use chart_analyzer::back::back_bundle_with;
use chart_analyzer::bundle::{AnalysisBundle, MeterSegment};
use chart_analyzer::front::front_with;
use synth::*;
use visualizer::{Chart, ChartState};

fn analysis(s: &Song) -> (AnalysisBundle, Truth) {
    let (pcm, truth) = render(s);
    let p = Params {
        enable_odd_meter: true,
        ..Params::default()
    };
    let b = back_bundle_with(&front_with(&pcm, &p), None, &p);
    b.validate().expect("a valid bundle");
    (b, truth)
}

/// The chart of a bundle as a controller has it: over the version 6 wire.
fn chart_of(b: &AnalysisBundle) -> Chart {
    let chart = Chart::from_bundle(b);
    let bytes = chart.encode().expect("encodes");
    assert_eq!(&bytes[..5], b"\xFFRCH\x06");
    let back = Chart::decode(&bytes).expect("decodes");
    assert_eq!(back.encode().unwrap(), bytes, "the wire round trip");
    back
}

/// The segment that owns time `t` (half open `[start, end)`, the last one closed).
fn seg_at(b: &AnalysisBundle, t: f64) -> &MeterSegment {
    let segs = &b.motion.meter_segments;
    segs.iter().rev().find(|s| s.start <= t).unwrap_or(&segs[0])
}

/// Quarter notes in the beat that starts at `t`.
fn quarters(b: &AnalysisBundle, t: f64) -> f64 {
    let s = seg_at(b, t);
    f64::from(s.beat_quarter_num) / f64::from(s.beat_quarter_den)
}

/// What the scene clock and the readouts say at one moment.
#[derive(Debug, Clone, Copy)]
struct Clock {
    /// Quarter notes since the first beat, the phase within the beat as the fraction.
    quarter_pos: f64,
    /// The bar of the grid, the phase within the bar as the fraction.
    bar: f64,
    /// The beat of the bar for an inspector, from 1 (`InspectMusic::of`'s own reading).
    beat_in_bar: u32,
    /// Quarter notes a minute over up to 8 beats around now.
    local_bpm: f64,
    beats_per_bar: f64,
}

impl From<ChartState> for Clock {
    fn from(s: ChartState) -> Self {
        Self {
            quarter_pos: s.beat,
            bar: s.bar,
            // As the inspector reads it: a thousandth of a beat is added for the rounding.
            beat_in_bar: ((s.bar.max(0.0) * s.beats_per_bar + 1e-3).floor() % s.beats_per_bar)
                as u32
                + 1,
            local_bpm: s.bpm,
            beats_per_bar: s.beats_per_bar,
        }
    }
}

fn clock_at(chart: &Chart, t: f64) -> Clock {
    chart.at(t).into()
}

/// The same clock by a stateful walk forward over the beats: the quarter phase is accumulated beat
/// by beat as the time passes each, with none of the chart's lookups. `times` ascend and lie
/// within `[beats[0].t, beats[last].t]`.
fn walk(b: &AnalysisBundle, times: &[f64]) -> Vec<(f64, f64, u32)> {
    let beats = &b.motion.beats;
    let mut out = vec![];
    let (mut j, mut q) = (0usize, 0.0f64);
    for &t in times {
        // Pass every beat whose successor has started.
        while j + 1 < beats.len() - 1 && beats[j + 1].t <= t {
            q += quarters(b, beats[j].t);
            j += 1;
        }
        let a = &beats[j];
        let phase = (t - a.t) / (beats[j + 1].t - a.t);
        let per_bar = i64::from(seg_at(b, a.t).beats_per_bar);
        let bar = a.bar as f64 + (a.pos as f64 + phase) / per_bar as f64;
        // A thousandth of a beat is added for the rounding, as `Clock::from` and `InspectMusic::of` do.
        let pos = ((a.pos as f64 + phase + 1e-3).floor() as i64).rem_euclid(per_bar) as u32 + 1;
        out.push((q + phase * quarters(b, a.t), bar, pos));
    }
    out
}

fn near(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * b.abs()
}

/// A small generator, so that the seeks are the same every run.
struct Lcg(u64);
impl Lcg {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Steady songs: the scene clock runs at the quarter-note tempo, the bar at one bar per
/// `bar_quarters`, the beat in the bar counts 1 to the segment's beats, the tempo is `bpm`.
fn steady(num: u32, den: u32, bars: usize, bpm: f64) {
    let m = meter(num, den);
    let (b, truth) = analysis(&song(vec![stretch(num, den, bars)], bpm));
    let chart = chart_of(&b);
    assert_eq!(b.motion.meter_segments.len(), 1, "{num}/{den}");
    let seg = &b.motion.meter_segments[0];
    assert_eq!(
        (seg.numerator, seg.denominator, seg.beats_per_bar),
        (num, den, m.beats_per_bar)
    );
    let (t0, t1) = (4.0, truth.duration - 4.0);
    let (c0, c1) = (clock_at(&chart, t0), clock_at(&chart, t1));
    // Quarter phase: bpm / 60 quarters a second.
    let rate = (c1.quarter_pos - c0.quarter_pos) / (t1 - t0);
    assert!(
        near(rate, bpm / 60.0, 0.01),
        "{num}/{den}: {rate} quarters a second"
    );
    // Bars: one per `bar_quarters` quarters.
    let bar_rate = (c1.bar - c0.bar) / (t1 - t0);
    assert!(
        near(bar_rate, bpm / 60.0 / m.bar_quarters(), 0.01),
        "{num}/{den}: {bar_rate} bars a second"
    );
    // The tempo everywhere inside the song.
    let mut rng = Lcg(1);
    for _ in 0..300 {
        let t = 3.0 + rng.unit() * (truth.duration - 6.0);
        let c = clock_at(&chart, t);
        assert!(
            near(c.local_bpm, bpm, 0.02),
            "{num}/{den} at {t}: {}",
            c.local_bpm
        );
        assert!((1..=m.beats_per_bar).contains(&c.beat_in_bar), "{c:?}");
        assert_eq!(c.beats_per_bar, f64::from(m.beats_per_bar), "{c:?}");
    }
}

#[test]
fn a_steady_seven_eight_runs_at_two_quarters_a_second_and_seven_beats_a_bar() {
    steady(7, 8, 24, 120.0);
}

#[test]
fn a_steady_nine_eight_and_twelve_eight_count_the_dotted_quarter_as_three_halves() {
    steady(9, 8, 20, 120.0);
    steady(12, 8, 14, 120.0);
}

#[test]
fn a_steady_five_four_seven_four_and_five_eight_hold_their_bars() {
    steady(5, 4, 20, 120.0);
    steady(7, 4, 14, 100.0);
    steady(5, 8, 32, 120.0);
}

#[test]
fn four_four_into_seven_eight_holds_120_across_the_cut_with_one_continuous_clock() {
    let s = song(vec![stretch(4, 4, 16), stretch(7, 8, 24)], 120.0);
    let (b, truth) = analysis(&s);
    let chart = chart_of(&b);
    assert_eq!(b.motion.meter_segments.len(), 2);
    let cut = b.motion.meter_segments[1].start;
    assert!((cut - truth.starts[1]).abs() < 0.1);
    // The tempo before, across and after the cut.
    for dt in [-6.0, -3.0, -1.0, -0.2, 0.0, 0.2, 1.0, 3.0, 6.0] {
        let c = clock_at(&chart, cut + dt);
        assert!(
            near(c.local_bpm, 120.0, 0.02),
            "{dt} s from the cut: {}",
            c.local_bpm
        );
    }
    // The quarter clock never goes back and never jumps: it moves 2 quarters a second all through.
    let mut prev = clock_at(&chart, 1.0);
    let mut t = 1.0;
    while t < truth.duration - 1.0 {
        t += 0.05;
        let c = clock_at(&chart, t);
        let step = (c.quarter_pos - prev.quarter_pos) / 0.05;
        assert!(
            step > 0.0 && near(step, 2.0, 0.35),
            "at {t}: {step} quarters a second"
        );
        assert!(c.bar >= prev.bar - 1e-9, "the bar went back at {t}");
        prev = c;
    }
    // At the cut the bar is a whole number and the beat in it is 1: it is a downbeat.
    let c = clock_at(&chart, cut);
    assert!(
        (c.bar - c.bar.round()).abs() < 1e-9 && c.beat_in_bar == 1,
        "{c:?}"
    );
    // Before the cut the bar has 4 beats, after it 7.
    assert_eq!(
        (
            clock_at(&chart, cut - 0.3).beats_per_bar,
            clock_at(&chart, cut + 0.3).beats_per_bar
        ),
        (4.0, 7.0)
    );
    assert!((1..=4).contains(&clock_at(&chart, cut - 0.3).beat_in_bar));
    let after: Vec<u32> = (0..40)
        .map(|i| clock_at(&chart, cut + 0.01 + f64::from(i) * 0.1).beat_in_bar)
        .collect();
    assert_eq!(*after.iter().max().unwrap(), 7, "{after:?}");
}

#[test]
fn random_seeks_give_the_clock_an_independent_forward_walk_gives() {
    let s = song(
        vec![stretch(4, 4, 12), stretch(7, 8, 20), stretch(9, 8, 8)],
        120.0,
    );
    let (b, truth) = analysis(&s);
    let chart = chart_of(&b);
    let beats = &b.motion.beats;
    let (first, last) = (beats[0].t, beats[beats.len() - 1].t);
    let mut rng = Lcg(42);
    let mut times: Vec<f64> = (0..400)
        .map(|_| first + rng.unit() * (last - first))
        .collect();
    // The cuts of the meter and the beats around them are in the set, with a hair either side.
    for seg in &b.motion.meter_segments[1..] {
        for dt in [-1e-3, 0.0, 1e-3] {
            times.push(seg.start + dt);
        }
    }
    times.sort_by(f64::total_cmp);
    let walked = walk(&b, &times);
    let mut prev: Option<Clock> = None;
    for (&t, &(q, bar, pos)) in times.iter().zip(&walked) {
        let c = clock_at(&chart, t);
        assert!(
            (c.quarter_pos - q).abs() < 1e-6 && (c.bar - bar).abs() < 1e-6 && c.beat_in_bar == pos,
            "at {t}: seek {c:?} against walk {q} {bar} {pos}"
        );
        if let Some(p) = prev {
            assert!(
                c.quarter_pos >= p.quarter_pos && c.bar >= p.bar - 1e-9,
                "{p:?} then {c:?}"
            );
        }
        let seg = seg_at(&b, t);
        assert!(
            (1..=seg.beats_per_bar).contains(&c.beat_in_bar)
                && c.beats_per_bar == f64::from(seg.beats_per_bar),
            "{t}: {c:?}"
        );
        prev = Some(c);
    }
    // The whole song's accumulated quarter notes are the beats' quarter notes (one per beat in
    // 4/4, a half in 7/8, three halves in 9/8).
    let end = clock_at(&chart, truth.duration - 0.01);
    let expect: f64 = truth
        .beats
        .iter()
        .map(|x| truth.meters[x.1].beat_quarters())
        .sum();
    assert!(
        near(end.quarter_pos, expect, 0.03),
        "{} against {expect}",
        end.quarter_pos
    );
}

#[test]
fn the_edges_a_downbeat_for_the_last_beat_and_a_time_before_the_first() {
    let (mut b, _) = analysis(&song(vec![stretch(7, 8, 24)], 120.0));
    // End the beat list on a downbeat: the last beat is the first of a bar.
    let k = b.motion.beats.iter().rposition(|x| x.pos == 0).unwrap();
    b.motion.beats.truncate(k + 1);
    let chart = chart_of(&b);
    let last = b.motion.beats[k].clone();
    let at_last = clock_at(&chart, last.t + 1e-3);
    assert_eq!(at_last.beat_in_bar, 1, "{at_last:?}");
    assert!(
        (at_last.bar - last.bar as f64).abs() < 0.01,
        "the last downbeat is bar {}, the clock says {}",
        last.bar,
        at_last.bar
    );
    // Just before it the bar is the last beat of the one before.
    let before_last = clock_at(&chart, last.t - 1e-3);
    assert_eq!(before_last.beat_in_bar, 7, "{before_last:?}");
    assert!(before_last.bar < last.bar as f64 && last.bar as f64 - before_last.bar < 0.01);
    // A time well after the last beat goes on along the last beat's length: the clock never goes
    // back and the beat in the bar stays in range.
    let mut prev = at_last;
    for i in 1..=200 {
        let c = clock_at(&chart, last.t + 0.05 * f64::from(i));
        assert!((1..=7).contains(&c.beat_in_bar), "{c:?}");
        assert!(
            c.quarter_pos >= prev.quarter_pos && c.bar >= prev.bar,
            "{prev:?} {c:?}"
        );
        prev = c;
    }
    // A time before the first beat has a negative phase: the bar and the quarter phase run back.
    let first = &b.motion.beats[0];
    let before = clock_at(&chart, first.t - 0.1);
    assert!(before.quarter_pos < 0.0, "{before:?}");
    assert!(before.bar < first.bar as f64, "{before:?}");
    assert!(
        (1..=7).contains(&before.beat_in_bar),
        "the beat in the bar stays in range: {before:?}"
    );
    assert_eq!(before.beats_per_bar, 7.0);
    // Before the song and with the song's very first beat the clock is as it is at the beat.
    let at_first = clock_at(&chart, first.t);
    assert!(
        at_first.quarter_pos.abs() < 1e-9 && at_first.beat_in_bar == 1,
        "{at_first:?}"
    );
    assert_eq!(chart.at(0.0).beats_per_bar, 7.0);
}

#[test]
fn the_wire_does_not_change_the_clock() {
    let s = song(vec![stretch(4, 4, 12), stretch(7, 8, 20)], 120.0);
    let (b, truth) = analysis(&s);
    let direct = Chart::from_bundle(&b);
    let chart = chart_of(&b);
    let mut rng = Lcg(7);
    for _ in 0..200 {
        let t = rng.unit() * truth.duration;
        assert_eq!(direct.at(t), chart.at(t), "{t}");
    }
}

#[test]
fn a_chart_that_counts_every_beat_as_a_quarter_note_reads_240_where_the_segments_read_120() {
    // What the segments fix: a chart with one segment of quarter-note beats (the version 2
    // reading, which `Chart::from_analysis` gives) counts every eighth-note beat of 7/8 as a
    // quarter note, so 7/8 at 120 quarter notes a minute reads 240 beats a minute.
    let (b, truth) = analysis(&song(vec![stretch(7, 8, 24)], 120.0));
    let t = truth.duration / 2.0;
    let old = Chart::from_analysis(b.to_chart());
    assert!(near(old.at(t).bpm, 240.0, 0.02), "{}", old.at(t).bpm);
    let new = chart_of(&b);
    assert!(near(new.at(t).bpm, 120.0, 0.02), "{}", new.at(t).bpm);
}

#[test]
fn a_bundle_of_the_default_analysis_reads_as_a_version_2_chart_did() {
    // With the odd-meter search off (the default) every song is one segment of quarter-note
    // beats: the beat counts the beats, the bar divides by the beats to the bar, as in version 2.
    let (pcm, _) = render(&song(vec![stretch(4, 4, 24)], 120.0));
    let p = Params::default();
    let b = back_bundle_with(&front_with(&pcm, &p), None, &p);
    assert_eq!(b.motion.meter_segments.len(), 1);
    let new = chart_of(&b);
    let old = Chart::from_analysis(b.to_chart());
    let beats = &b.motion.beats;
    let mut rng = Lcg(3);
    for _ in 0..300 {
        let t = rng.unit() * b.duration;
        assert_eq!(new.at(t), old.at(t), "{t}");
    }
    // The version 2 formulas, written out, to the last bit.
    let per_bar = f64::from(b.motion.meter.beats_per_bar);
    for _ in 0..500 {
        let t = -1.0 + rng.unit() * (b.duration + 2.0);
        let i = beats
            .partition_point(|x| x.t <= t)
            .saturating_sub(1)
            .min(beats.len() - 2);
        let (a, next) = (&beats[i], &beats[i + 1]);
        let phase = (t - a.t) / (next.t - a.t).max(1e-3);
        let (lo, hi) = (i.saturating_sub(4), (i + 4).min(beats.len() - 1));
        let state = new.at(t);
        assert_eq!(state.beat, i as f64 + phase, "{t}");
        assert_eq!(
            state.bpm,
            60.0 * (hi - lo) as f64 / (beats[hi].t - beats[lo].t).max(1e-3),
            "{t}"
        );
        assert_eq!(
            state.bar,
            a.bar as f64 + (a.pos as f64 + phase) / per_bar,
            "{t}"
        );
        assert_eq!(state.beats_per_bar, per_bar);
    }
}

/// A bundle of 4/4 whose last beat, at 2 s, is the downbeat of the 7/8 that follows it.
fn four_four_to_the_last_beat() -> AnalysisBundle {
    use chart_analyzer::chart::Beat;

    let mut b = chart_analyzer::analyze_bundle(&[0.0; 4410]);
    let beat = |t: f64, bar: i64, pos: i64| Beat {
        t,
        bar,
        pos,
        strength: 1.0,
        confidence: 0.9,
    };
    b.duration = 20.0;
    b.motion.beats = vec![
        beat(0.0, 0, 0),
        beat(0.5, 0, 1),
        beat(1.0, 0, 2),
        beat(1.5, 0, 3),
        beat(2.0, 1, 0),
    ];
    b.motion.meter.beats_per_bar = 4;
    let seg = |start, end, numerator, denominator, beats_per_bar, num, den| MeterSegment {
        start,
        end,
        numerator,
        denominator,
        beats_per_bar,
        beat_quarter_num: num,
        beat_quarter_den: den,
        confidence: 0.9,
    };
    b.motion.meter_segments = vec![seg(0.0, 2.0, 4, 4, 4, 1, 1), seg(2.0, 20.0, 7, 8, 7, 1, 2)];
    let frames = 41;
    let c = &mut b.curves;
    c.hop = 0.5;
    for curve in [
        &mut c.loudness,
        &mut c.brightness,
        &mut c.percussive,
        &mut c.beat_conf,
        &mut c.feel,
        &mut c.harmonic_change,
        &mut c.note_density,
        &mut c.swell,
        &mut c.drum_weight,
    ] {
        *curve = vec![0.5; frames];
    }
    // No sections, so nothing is announced.
    c.anticipation = vec![0.0; frames];
    b.structure.sections.clear();
    b.structure.section_loudness_lu.clear();
    b.structure.section_stats.clear();
    b.validate().expect("a whole bundle");
    b
}

#[test]
fn a_seven_eight_that_starts_at_the_last_beat_is_seven_eight_from_there_on() {
    let b = four_four_to_the_last_beat();
    let chart = chart_of(&b);
    // Before the last beat: 4/4, the bar of four.
    let before = chart.at(1.75);
    assert_eq!((before.beats_per_bar, before.bar_quarters), (4.0, 4.0));
    assert!((before.bar - 3.5 / 4.0).abs() < 1e-9);
    // From it: 7 beats to the bar of 3.5 quarter notes, at 120 quarter notes a minute (an eighth
    // note beat is a quarter of a second), and the bar goes on from the downbeat of bar 1.
    for (t, beat_of_bar) in [(2.0, 0.0), (2.25, 1.0), (2.5, 2.0), (3.5, 6.0)] {
        let s = chart.at(t);
        assert_eq!((s.beats_per_bar, s.bar_quarters), (7.0, 3.5), "{t}");
        assert!(
            (s.bar - (1.0 + beat_of_bar / 7.0)).abs() < 1e-9,
            "{t}: {}",
            s.bar
        );
        assert!((s.bpm - 120.0).abs() < 1e-9, "{t}: {}", s.bpm);
        assert!((s.beat - (4.0 + (t - 2.0) * 2.0)).abs() < 1e-9, "{t}");
        // The inspector's reading: the beat of the bar.
        let c = clock_at(&chart, t);
        assert_eq!(c.beat_in_bar, beat_of_bar as u32 + 1, "{t}: {c:?}");
    }
    // Never a beat in a bar out of range, nor a clock that goes back, far past the last beat.
    let mut prev = clock_at(&chart, 1.9);
    for i in 0..400 {
        let c = clock_at(&chart, 1.9 + 0.01 * f64::from(i));
        assert!(
            (1..=7).contains(&c.beat_in_bar) || c.beats_per_bar == 4.0,
            "{c:?}"
        );
        assert!(
            c.quarter_pos >= prev.quarter_pos && c.bar >= prev.bar,
            "{prev:?} {c:?}"
        );
        prev = c;
    }
}
