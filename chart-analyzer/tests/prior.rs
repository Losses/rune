//! The semantic prior (`src/prior.rs`): a prior that is `None`, empty, all
//! rejected or that no stage reads is the pure signal analysis to the bit; a beatless hint fades
//! the beats' visual weight and leaves the grid; a drum prior lowers an ambiguous song's weight
//! for the relabel and the chart, and never the weight the octave stage reads.

use chart_analyzer::back::{rhythm, rhythm_with_prior};
use chart_analyzer::chart::Chart;
use chart_analyzer::front::{SR, front_with};
use chart_analyzer::prior::{PriorValue, SanitizedPrior, SemanticPrior};
use chart_analyzer::{
    Params, analyze_bundle_with, analyze_bundle_with_prior, analyze_with, analyze_with_prior,
};
use std::f64::consts::TAU;

fn v(value: f64, confidence: f64) -> Option<PriorValue> {
    Some(PriorValue { value, confidence })
}

/// 24 s at 120 bpm: a 70 Hz plus 2.5 kHz burst on the beat, a 6 kHz tick on the offbeat.
fn drum_song() -> Vec<f32> {
    let mut x = vec![0.0f64; SR * 24];
    for k in 0..48 {
        let beat = 0.25 + 0.5 * k as f64;
        for (start, weight, decay, hz, second) in [
            (beat, 1.0, 0.05, 70.0, Some(2500.0)),
            (beat + 0.25, 0.2, 0.02, 6000.0, None),
        ] {
            let first = (start * SR as f64).ceil() as usize;
            for (i, s) in x.iter_mut().enumerate().skip(first) {
                let t = i as f64 / SR as f64 - start;
                let tone = (TAU * hz * t).sin() + second.map_or(0.0, |s| 0.5 * (TAU * s * t).sin());
                *s += weight * (-t / decay).exp() * tone;
            }
        }
    }
    x.iter().map(|s| (0.3 * s) as f32).collect()
}

/// 24 s of a solo piano-like voice, a decaying chord every 2/3 s (90 bpm).
fn piano_song() -> Vec<f32> {
    let mut x = vec![0.0f64; SR * 24];
    for k in 0..36 {
        let start = 0.2 + k as f64 * 2.0 / 3.0;
        let f0 = 110.0 * 2f64.powf([0.0, 4.0, 7.0, 12.0][k % 4] / 12.0);
        let first = (start * SR as f64).ceil() as usize;
        for (i, s) in x
            .iter_mut()
            .enumerate()
            .skip(first)
            .take((0.9 * SR as f64) as usize)
        {
            let t = i as f64 / SR as f64 - start;
            let tone: f64 = (1..=5)
                .map(|h| (TAU * f0 * h as f64 * t).sin() / h as f64)
                .sum();
            *s += (-t / 0.35).exp() * tone;
        }
    }
    x.iter().map(|s| (0.2 * s) as f32).collect()
}

fn same(a: &Chart, b: &Chart) -> bool {
    a == b
}

/// Every non-trivial prior that must read as no prior.
fn rejected_priors() -> Vec<SemanticPrior> {
    vec![
        SemanticPrior::default(),
        SemanticPrior {
            drum_presence: v(-1.0, 0.9),
            acoustic_solo: v(1.5, 0.9),
            instrumental: v(f64::NAN, 1.0),
            tempo_hint_bpm: v(10_000.0, 1.0),
            beatless_hint: v(0.5, 2.0),
            odd_meter_hint: v(0.5, -0.1),
            key_hint: None,
        },
        SemanticPrior {
            drum_presence: v(0.1, f64::INFINITY),
            acoustic_solo: v(0.9, 0.0),
            tempo_hint_bpm: v(f64::NAN, 1.0),
            beatless_hint: v(0.9, 0.49),
            ..SemanticPrior::default()
        },
        // Valid, but nothing in the analysis reads these (3a).
        SemanticPrior {
            odd_meter_hint: v(0.9, 0.9),
            instrumental: v(0.9, 0.9),
            ..SemanticPrior::default()
        },
    ]
}

#[test]
fn a_prior_that_is_empty_rejected_or_unread_is_the_pure_analysis_to_the_bit() {
    let params = Params::default();
    for samples in [drum_song(), piano_song()] {
        let base = analyze_with(&samples, &params).unwrap();
        assert!(same(
            &base,
            &analyze_with_prior(&samples, None, &params).unwrap()
        ));
        let bundle = analyze_bundle_with(&samples, &params).unwrap();
        assert!(!bundle.tempo.prior_used && !bundle.tempo.adjustments.prior_shifted);
        for prior in rejected_priors() {
            let chart = analyze_with_prior(&samples, Some(&prior), &params).unwrap();
            assert!(same(&base, &chart), "{prior:?}");
            let b = analyze_bundle_with_prior(&samples, Some(&prior), &params).unwrap();
            assert!(same(&base, &b.to_chart()), "{prior:?}");
            assert_eq!(
                serde_json::to_string(&bundle.tempo).unwrap(),
                serde_json::to_string(&b.tempo).unwrap(),
                "prior_used must stay false: {prior:?}"
            );
        }
    }
}

#[test]
fn the_beatless_hint_fades_the_beats_and_leaves_the_grid() {
    let params = Params::default();
    let samples = drum_song();
    let base = analyze_with(&samples, &params).unwrap();
    assert!(base.beats.len() > 20, "the song has a grid");
    let at = |hint: f64| {
        let prior = SemanticPrior {
            beatless_hint: v(hint, 1.0),
            ..SemanticPrior::default()
        };
        analyze_with_prior(&samples, Some(&prior), &params).unwrap()
    };
    // Hint 0 takes nothing off: the chart is the pure one.
    assert!(same(&base, &at(0.0)));
    let mut prev = base.clone();
    for i in 1..=10 {
        let c = at(i as f64 / 10.0);
        // The grid: the same beats at the same times, bars and positions.
        assert_eq!(c.beats.len(), base.beats.len());
        for (a, b) in c.beats.iter().zip(&base.beats) {
            assert_eq!((a.t, a.bar, a.pos), (b.t, b.bar, b.pos));
            assert!(a.strength <= b.strength + 1e-9);
        }
        assert_eq!(
            (c.tempo.bpm, c.meter.beats_per_bar),
            (base.tempo.bpm, base.meter.beats_per_bar)
        );
        // The weight of each beat and of the curve goes down with the hint.
        for (a, b) in c.beats.iter().zip(&prev.beats) {
            assert!(a.confidence <= b.confidence + 1e-9);
        }
        for (a, b) in c.curves.beat_conf.iter().zip(&prev.curves.beat_conf) {
            assert!(a <= &(b + 1e-9));
        }
        prev = c;
    }
    let sum = |c: &Chart| c.beats.iter().map(|b| b.confidence).sum::<f64>();
    assert!(
        sum(&prev) < 0.5 * sum(&base),
        "hint 1 takes most of it away"
    );
    // The streams and the other curves are the pure analysis's.
    assert_eq!(prev.streams.low.events, base.streams.low.events);
    assert_eq!(prev.curves.drum_weight, base.curves.drum_weight);
    let prior = SemanticPrior {
        beatless_hint: v(0.7, 0.8),
        ..SemanticPrior::default()
    };
    let b = analyze_bundle_with_prior(&samples, Some(&prior), &params).unwrap();
    assert!(b.tempo.prior_used && !b.tempo.adjustments.prior_shifted);
    assert_eq!(b.validate(), Ok(()));
}

/// Every measure counts as ambiguous: the drum ramp is open from 0 and the clear limit is 1.
fn ambiguous() -> Params {
    Params {
        drum_a: 0.0,
        drum_b: 0.0,
        drum_clear_upper: 1.0,
        ..Params::default()
    }
}

#[test]
fn a_no_drums_prior_lowers_the_relabel_weight_and_not_the_octave_weight() {
    let params = ambiguous();
    let samples = piano_song();
    let f = front_with(&samples, &params);
    let (nf, nc) = (f.flux.len(), f.loud.len());
    let none = rhythm(&f, nf, nc, &params);
    assert_eq!((none.drum_weight, none.drum_weight_octave), (1.0, 1.0));
    let sem = SemanticPrior {
        drum_presence: v(0.0, 1.0),
        acoustic_solo: v(1.0, 1.0),
        ..SemanticPrior::default()
    }
    .sanitize(&params);
    let r = rhythm_with_prior(&f, nf, nc, &params, None, Some(&sem));
    // 1 - atten_max * conf * (1 - p_sem) with p_sem 0 and conf 1.
    let want = 1.0 - params.prior_drum_atten_max;
    assert!((r.drum_weight - want).abs() < 1e-12, "{}", r.drum_weight);
    assert_eq!(
        r.drum_weight_octave, 1.0,
        "the octave stage reads the signal's weight"
    );

    // The chart carries the fused weight, and the relabel that a weight of 1 would skip runs.
    let prior = SemanticPrior {
        drum_presence: v(0.0, 1.0),
        acoustic_solo: v(1.0, 1.0),
        ..SemanticPrior::default()
    };
    let with = analyze_with_prior(&samples, Some(&prior), &params).unwrap();
    let without = analyze_with(&samples, &params).unwrap();
    assert_eq!(without.drum_weight, 1.0);
    assert_eq!(with.drum_weight, round3(want));
    let drums = |c: &Chart| {
        c.streams.low.events.len() + c.streams.mid.events.len() + c.streams.high.events.len()
    };
    assert!(drums(&with) <= drums(&without));
    assert!(
        with.curves
            .drum_weight
            .iter()
            .all(|&w| (0.0..=1.0).contains(&w))
    );
    // The tempo is the signal's: the octave stage did not see the prior's weight.
    assert_eq!(with.tempo.bpm, without.tempo.bpm);
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

#[test]
fn a_drum_prior_that_says_drums_changes_nothing() {
    let params = ambiguous();
    let samples = piano_song();
    let prior = SemanticPrior {
        drum_presence: v(1.0, 1.0),
        acoustic_solo: v(0.0, 1.0),
        ..SemanticPrior::default()
    };
    let with = analyze_with_prior(&samples, Some(&prior), &params).unwrap();
    assert!(same(&with, &analyze_with(&samples, &params).unwrap()));
}

#[test]
fn drums_above_the_clear_limit_cannot_be_erased_by_a_prior() {
    let samples = drum_song();
    let prior = SemanticPrior {
        drum_presence: v(0.0, 1.0),
        acoustic_solo: v(1.0, 1.0),
        ..SemanticPrior::default()
    };
    // The synthetic kit's measure is 0.114: inside the default ambiguous band, so the prior may
    // lower it there ...
    let params = Params::default();
    let f = front_with(&samples, &params);
    let (nf, nc) = (f.flux.len(), f.loud.len());
    let m = rhythm(&f, nf, nc, &params).song_measure;
    assert!(m > params.drum_b);
    let lowered = analyze_with_prior(&samples, Some(&prior), &params).unwrap();
    assert!(lowered.drum_weight < 1.0 || m > params.drum_clear_upper);
    // ... and with the clear limit under it the prior cannot touch the song.
    let loud = Params {
        drum_clear_upper: (m * 0.9).max(params.drum_b),
        ..Params::default()
    };
    let with = analyze_with_prior(&samples, Some(&prior), &loud).unwrap();
    assert!(same(&with, &analyze_with(&samples, &loud).unwrap()));
    assert_eq!(with.drum_weight, 1.0);
}

#[test]
fn a_tempo_hint_that_leaves_the_choice_leaves_the_grid() {
    let params = Params::default();
    let samples = drum_song();
    let base = analyze_with(&samples, &params).unwrap();
    // The hint is the song's own tempo: the choice stays and so does everything else.
    let prior = SemanticPrior {
        tempo_hint_bpm: v(base.tempo.bpm, 1.0),
        ..SemanticPrior::default()
    };
    let c = analyze_with_prior(&samples, Some(&prior), &params).unwrap();
    assert!(same(&base, &c));
    let b = analyze_bundle_with_prior(&samples, Some(&prior), &params).unwrap();
    assert!(b.tempo.prior_used && !b.tempo.adjustments.prior_shifted);
    // A hint far from every octave candidate cannot move the choice either (no tie, or no octave).
    let far = SemanticPrior {
        tempo_hint_bpm: v(base.tempo.bpm / 2.0, 1.0),
        ..SemanticPrior::default()
    };
    let c = analyze_with_prior(&samples, Some(&far), &params).unwrap();
    assert!(
        c.beats.iter().zip(&base.beats).all(|(a, b)| a.t == b.t) || c.tempo.bpm != base.tempo.bpm
    );
}

#[test]
fn a_prior_reads_by_params_that_validate() {
    let p = Params {
        prior_tempo_max_shift_oct: 0.5,
        ..Params::default()
    };
    assert_eq!(p.validate().unwrap_err().field, "prior_tempo_max_shift_oct");
    let p = Params {
        prior_w_acoustic_solo: 0.5,
        ..Params::default()
    };
    assert_eq!(p.validate().unwrap_err().field, "prior_w_acoustic_solo");
    let d = Params::default();
    let p = Params {
        drum_clear_upper: d.drum_b / 2.0,
        ..d
    };
    assert_eq!(p.validate().unwrap_err().field, "drum_clear_upper");
    assert!(SanitizedPrior::default().is_empty());
}

/// A kick every `ibi` seconds, every second one `alt` as strong.
fn click_song(ibi: f64, alt: f64) -> Vec<f32> {
    let n = (28.0 / ibi) as usize;
    let mut x = vec![0.0f64; SR * 28];
    for k in 0..n {
        let start = 0.2 + k as f64 * ibi;
        let w = if k % 2 == 1 { alt } else { 1.0 };
        let first = (start * SR as f64).ceil() as usize;
        for (i, s) in x
            .iter_mut()
            .enumerate()
            .skip(first)
            .take((0.2 * SR as f64) as usize)
        {
            let t = i as f64 / SR as f64 - start;
            *s += w * (-t / 0.04).exp() * ((TAU * 70.0 * t).sin() + 0.5 * (TAU * 2500.0 * t).sin());
        }
    }
    x.iter().map(|s| (0.3 * s) as f32).collect()
}

fn hinted(bpm: f64) -> SemanticPrior {
    SemanticPrior {
        tempo_hint_bpm: v(bpm, 1.0),
        ..SemanticPrior::default()
    }
}

#[test]
fn a_tempo_hint_flips_a_tied_octave_end_to_end() {
    // A kick every 0.32 s (188 bpm), every second one 0.9 as strong: the signal reads 188 bpm and
    // the 94 bpm octave scores about as well. A hint of 100 bpm takes the slow octave.
    let params = Params::default();
    let samples = click_song(0.32, 0.9);
    let none = analyze_bundle_with_prior(&samples, None, &params).unwrap();
    assert!((none.tempo.bpm - 187.56).abs() < 0.5, "{}", none.tempo.bpm);
    let b = analyze_bundle_with_prior(&samples, Some(&hinted(100.0)), &params).unwrap();
    assert!(b.tempo.prior_used && b.tempo.adjustments.prior_shifted);
    assert!(
        (b.tempo.bpm - none.tempo.bpm / 2.0).abs() < 0.5,
        "{}",
        b.tempo.bpm
    );
    assert_eq!(b.validate(), Ok(()));
    // A hint at the signal's own octave leaves the whole chart as it was, to the bit.
    let base = analyze_with(&samples, &params).unwrap();
    let kept_chart = analyze_with_prior(&samples, Some(&hinted(200.0)), &params).unwrap();
    assert!(same(&base, &kept_chart));
    let kept = analyze_bundle_with_prior(&samples, Some(&hinted(200.0)), &params).unwrap();
    assert!(kept.tempo.prior_used && !kept.tempo.adjustments.prior_shifted);
}

#[test]
fn a_challenger_just_outside_the_tie_leaves_the_grid_identical() {
    // Kicks every 0.3 s (200 bpm), every second 0.9 as strong: 200 bpm scores about 0.96 of the
    // strongest. A hint of 200 takes it within the default tie (0.1), and not within a tie of 0.02: the
    // challenger's score sits between 1 / 1.04 and 1 / 1.02 of the strongest.
    let samples = click_song(0.3, 0.9);
    let loose = Params::default();
    let b = analyze_bundle_with_prior(&samples, Some(&hinted(200.0)), &loose).unwrap();
    assert!(b.tempo.adjustments.prior_shifted);
    let tight = Params {
        prior_tempo_tie_delta: 0.02,
        ..Params::default()
    };
    let base = analyze_with(&samples, &tight).unwrap();
    let c = analyze_with_prior(&samples, Some(&hinted(200.0)), &tight).unwrap();
    assert!(
        same(&base, &c),
        "the beat grid and every other field are the signal's"
    );
    assert!(!c.beats.is_empty());
    let b = analyze_bundle_with_prior(&samples, Some(&hinted(200.0)), &tight).unwrap();
    assert!(b.tempo.prior_used && !b.tempo.adjustments.prior_shifted);
}
