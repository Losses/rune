//! The beatless hint (`SemanticPrior::beatless_hint`) through the real chart: the analysis keeps
//! the beat grid where the signal put it and only lowers the beats' confidence and the beat
//! curve, so what the scenes read of the beat (`ChartState::beat_confidence`, `pulse`) fades
//! smoothly with the hint while the beats, the tempo and the scene clock do not move.

#[path = "../../chart-analyzer/tests/support/odd_meter_synth.rs"]
mod synth;

use chart_analyzer::back::back_with_prior;
use chart_analyzer::front::{Front, front_with};
use chart_analyzer::{Params, PriorValue, SemanticPrior};
use synth::*;
use visualizer::{Chart, ChartEvent, ChartEventKind};

fn chart_with_hint(front: &Front, hint: Option<f64>) -> Chart {
    let p = Params::default();
    let prior = hint.map(|h| SemanticPrior {
        beatless_hint: Some(PriorValue {
            value: h,
            confidence: 1.0,
        }),
        ..SemanticPrior::default()
    });
    Chart::from_analysis(back_with_prior(front, None, prior.as_ref(), &p))
}

fn beat_times(chart: &Chart) -> Vec<f32> {
    let mut out: Vec<ChartEvent> = vec![];
    chart.events_in(0.0, 1e6, &mut out);
    out.iter()
        .filter(|e| e.kind == ChartEventKind::Beat)
        .map(|e| e.time)
        .collect()
}

#[test]
fn the_grid_stays_and_the_beat_response_fades_smoothly_with_the_hint() {
    let (pcm, _) = render(&song(vec![stretch(4, 4, 18)], 120.0));
    let p = Params::default();
    let front = front_with(&pcm, &p);
    let base = chart_with_hint(&front, None);
    let grid = beat_times(&base);
    assert!(grid.len() > 20, "a grid to look at: {}", grid.len());
    let t = f64::from(grid[grid.len() / 2]) + 0.1;
    let s0 = base.at(t);
    assert!(s0.bpm > 0.0 && s0.beat_confidence > 0.0 && s0.pulse > 0.0);

    // A hint of 0 is the chart of no prior, to the byte.
    let zero = chart_with_hint(&front, Some(0.0));
    assert_eq!(zero.encode().unwrap(), base.encode().unwrap());

    let (mut prev_conf, mut prev_pulse) = (f64::INFINITY, f64::INFINITY);
    let mut seen = vec![];
    for i in 0..=10 {
        let hint = f64::from(i) / 10.0;
        let chart = chart_with_hint(&front, Some(hint));
        assert_eq!(beat_times(&chart), grid, "the grid at hint {hint}");
        let s = chart.at(t);
        assert_eq!((s.bpm, s.beat, s.bar), (s0.bpm, s0.beat, s0.bar), "{hint}");
        assert!(s.beat_confidence <= prev_conf, "confidence at {hint}");
        assert!(s.pulse <= prev_pulse, "pulse at {hint}");
        assert!((0.0..=1.0).contains(&s.beat_confidence));
        (prev_conf, prev_pulse) = (s.beat_confidence, s.pulse);
        seen.push(s.beat_confidence);
    }
    assert!(
        seen[10] < 0.5 * seen[0],
        "the response is much lower at a hint of 1: {seen:?}"
    );
    // Smooth: no step between neighbours is larger than a third of the full range.
    let range = seen[0] - seen[10];
    assert!(
        seen.windows(2).all(|w| w[0] - w[1] <= range / 3.0),
        "{seen:?}"
    );
}

/// The strength of each beat as a scene reads it (`events_in`).
fn beat_strengths(chart: &Chart) -> Vec<f32> {
    let mut out: Vec<ChartEvent> = vec![];
    chart.events_in(0.0, 1e6, &mut out);
    out.iter()
        .filter(|e| e.kind == ChartEventKind::Beat)
        .map(|e| e.strength)
        .collect()
}

#[test]
fn the_beat_events_never_rise_with_the_hint_and_a_full_hint_makes_them_silent() {
    let (pcm, _) = render(&song(vec![stretch(4, 4, 18)], 120.0));
    let front = front_with(&pcm, &Params::default());
    let mut prev = beat_strengths(&chart_with_hint(&front, None));
    assert!(prev.len() > 20);
    let first = prev.clone();
    for i in 0..=10 {
        let now = beat_strengths(&chart_with_hint(&front, Some(f64::from(i) / 10.0)));
        assert_eq!(now.len(), prev.len());
        // Smoothly lower, never higher; there is no floor: `events_in` hands the strength as the
        // chart has it, so the hint can take a beat to nothing.
        for (a, b) in now.iter().zip(&prev) {
            assert!(a <= b, "{a} {b}");
        }
        prev = now;
    }
    assert!(
        prev.iter().sum::<f32>() < 0.7 * first.iter().sum::<f32>(),
        "the strong beats fade at a hint of 1"
    );
    // With the attenuation at 1 and a hint of 1 at full confidence the beats are silent for a
    // scene (the default attenuation, 0.8, leaves a fifth of the strength).
    let p = Params {
        prior_beatless_atten: 1.0,
        ..Params::default()
    };
    let prior = SemanticPrior {
        beatless_hint: Some(PriorValue {
            value: 1.0,
            confidence: 1.0,
        }),
        ..SemanticPrior::default()
    };
    let chart = Chart::from_analysis(back_with_prior(&front, None, Some(&prior), &p));
    let mut out: Vec<ChartEvent> = vec![];
    chart.events_in(0.0, 1e6, &mut out);
    let beats: Vec<&ChartEvent> = out
        .iter()
        .filter(|e| e.kind == ChartEventKind::Beat)
        .collect();
    assert!(!beats.is_empty());
    assert!(
        beats
            .iter()
            .all(|e| e.strength < 0.02 && e.beat_is_silent()),
        "{:?}",
        beats.iter().map(|e| e.strength).collect::<Vec<_>>()
    );
}

/// The `build` and `dynamics` signals read the song, not the beat: the beatless hint lowers the beat's
/// confidence and the pulse, and leaves `build` and `dynamics` (which come from the sections and
/// the loudness range) where they were.
#[test]
fn build_and_dynamics_do_not_move_with_the_beatless_hint() {
    let (pcm, _) = render(&song(vec![stretch(4, 4, 18)], 120.0));
    let front = front_with(&pcm, &Params::default());
    let base = chart_with_hint(&front, None);
    let t_end = 130.0;
    let mut t = 0.0;
    let at = |chart: &Chart, t: f64| {
        let s = chart.at(t);
        (
            s.anticipation.to_bits(),
            s.lra.to_bits(),
            s.drum_weight.to_bits(),
        )
    };
    while t < t_end {
        let want = at(&base, t);
        for i in 1..=10 {
            let chart = chart_with_hint(&front, Some(f64::from(i) / 10.0));
            assert_eq!(at(&chart, t), want, "hint {i} at {t}");
        }
        t += 7.3;
    }
}
