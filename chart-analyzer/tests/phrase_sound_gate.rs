//! Sound gates: a phrase starts, and a stream leads, only where the song has sound (over the
//! EBU Tech 3342 relative gate), never in silence.

use std::f64::consts::TAU;

use chart_analyzer::front::{CFPS, SR};
use chart_analyzer::sections::{FEATURES, Feature, phrase_starts};
use chart_analyzer::{Params, analyze};

/// A phrase starts only where the song has sound, that is where
/// the K-weighted momentary loudness is over the EBU Tech 3342 relative gate (the `voiced` of
/// `SongLoudness`, handed in as 1 and 0), the same sound the lead stream uses.
#[test]
fn a_phrase_starts_only_where_the_song_has_sound() {
    let p = Params::default();
    let mut stack: Vec<Feature> = vec![[0.0; FEATURES]; 400];
    for f in &mut stack[200..] {
        *f = [1.0; FEATURES];
    }
    let ctimes: Vec<f64> = (0..stack.len()).map(|i| i as f64 / CFPS).collect();
    let loud = phrase_starts(&stack, &ctimes, &vec![0.5; stack.len()], &p);
    assert!(!loud.is_empty());
    let floor = phrase_starts(&stack, &ctimes, &vec![0.0; stack.len()], &p);
    assert!(floor.is_empty(), "no sound is no phrase: {floor:?}");
}

/// A stream leads only where the song has sound (over the
/// Tech 3342 relative gate). A song of kicks over a tone with 8 s of digital silence in its middle
/// has no leading stream there.
#[test]
fn nothing_leads_where_the_song_has_no_sound() {
    let mut samples = vec![0.0f32; 24 * SR];
    for (i, v) in samples.iter_mut().enumerate() {
        let t = i as f64 / SR as f64;
        if (8.0..16.0).contains(&t) {
            continue;
        }
        let hit = (t % 0.5) * 40.0;
        *v = (0.3 * (TAU * 220.0 * t).sin() + 0.7 * (TAU * 60.0 * t).sin() * (-hit).exp()) as f32;
    }
    let chart = analyze(&samples);
    assert!(
        chart
            .lead
            .iter()
            .all(|l| l.stream.is_none() || l.end <= 9.0 || l.start >= 15.0),
        "the gate decides: {:?}",
        chart.lead
    );
    assert!(
        chart
            .lead
            .iter()
            .any(|l| l.stream.is_some() && l.start < 8.0),
        "{:?}",
        chart.lead
    );
}
