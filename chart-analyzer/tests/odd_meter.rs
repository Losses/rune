//! The odd-meter analysis (`Params::enable_odd_meter`, `src/meter.rs`): odd and changing meters and the 3/2 tempo, on
//! synthetic songs whose beats, downbeats, meter changes and quarter-note tempo are known by
//! construction (`support/odd_meter_synth.rs`), with the songs that must not be changed beside them.
//!
//! Every analysis here has `enable_odd_meter` on unless it says it is the baseline. What each test
//! checks: the meter of every stretch, where one meter changes into another, the quarter-note
//! tempo (4/4 into 7/8 at one quarter-note tempo stays at it), the beats' and downbeats' F-measure
//! against the truth, and `AnalysisBundle::validate()` of every bundle.

#[path = "support/metrics.rs"]
mod metrics;
#[path = "support/odd_meter_synth.rs"]
mod synth;

use chart_analyzer::Params;
use chart_analyzer::back::{back_bundle_with, back_with};
use chart_analyzer::bundle::AnalysisBundle;
use chart_analyzer::front::front_with;
use synth::*;

/// The odd-meter search on. The slow parity candidate is off here: it is a separate way to the slow
/// octave (a song whose beats alternate in strength), and a kick and snare that fall every dotted
/// quarter make it read a 3-over-2 song at half its fast grid, where these tests look at what the
/// meter search does with the fast one. The search is off in production (`enable_odd_meter`).
fn on() -> Params {
    Params {
        enable_odd_meter: true,
        slow_parity_ratio: f64::INFINITY,
        ..Params::default()
    }
}

fn bundle(s: &Song, p: &Params) -> (AnalysisBundle, Truth) {
    let (pcm, truth) = render(s);
    let b = back_bundle_with(&front_with(&pcm, p), None, p);
    b.validate()
        .unwrap_or_else(|e| panic!("the bundle is not valid: {e}"));
    (b, truth)
}

/// The meters of the segments, in order, as `num/den`.
fn meters(b: &AnalysisBundle) -> Vec<String> {
    b.motion
        .meter_segments
        .iter()
        .map(|s| format!("{}/{}", s.numerator, s.denominator))
        .collect()
}

fn beat_times(b: &AnalysisBundle) -> Vec<f64> {
    b.motion.beats.iter().map(|x| x.t).collect()
}

fn downbeat_times(b: &AnalysisBundle) -> Vec<f64> {
    b.motion
        .beats
        .iter()
        .filter(|x| x.pos == 0)
        .map(|x| x.t)
        .collect()
}

/// Beat F-measure of the analysis against the truth's beats, from `from` s on.
fn beat_f(b: &AnalysisBundle, truth: &Truth, from: f64) -> f64 {
    let t: Vec<f64> = truth
        .beats
        .iter()
        .map(|x| x.0)
        .filter(|&x| x >= from)
        .collect();
    let e: Vec<f64> = beat_times(b).into_iter().filter(|&x| x >= from).collect();
    metrics::beat_f(&t, &e)
}

fn down_f(b: &AnalysisBundle, truth: &Truth, from: f64) -> f64 {
    let t: Vec<f64> = truth
        .downbeats
        .iter()
        .copied()
        .filter(|&x| x >= from)
        .collect();
    let e: Vec<f64> = downbeat_times(b)
        .into_iter()
        .filter(|&x| x >= from)
        .collect();
    metrics::beat_f(&t, &e)
}

/// The quarter-note tempo over 16-beat spans from the bundle's own beats and segments: the sum of
/// each beat's quarter notes over the time it took.
fn local_bpms(b: &AnalysisBundle) -> Vec<f64> {
    let beats = &b.motion.beats;
    let q = |t: f64| {
        let s = b
            .motion
            .meter_segments
            .iter()
            .rev()
            .find(|s| s.start <= t)
            .unwrap_or(&b.motion.meter_segments[0]);
        f64::from(s.beat_quarter_num) / f64::from(s.beat_quarter_den)
    };
    (16..beats.len())
        .map(|i| {
            let quarters: f64 = beats[i - 16..i].iter().map(|x| q(x.t)).sum();
            60.0 * quarters / (beats[i].t - beats[i - 16].t)
        })
        .collect()
}

fn near(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * b.abs()
}

const METERS: [(u32, u32, usize); 8] = [
    (5, 4, 20),
    (7, 4, 14),
    (5, 8, 32),
    (7, 8, 24),
    (9, 8, 20),
    (12, 8, 14),
    (6, 8, 28),
    (3, 4, 28),
];

#[test]
fn a_song_in_one_odd_meter_is_read_in_it_at_its_quarter_note_tempo() {
    let mut cells = 0;
    for (n, d, bars) in METERS {
        for bpm in [100.0, 120.0, 150.0] {
            for seed in [7, 11] {
                let mut s = song(vec![stretch(n, d, bars)], bpm);
                s.seed = seed;
                let (b, truth) = bundle(&s, &on());
                let want = format!("{n}/{d}");
                assert_eq!(
                    meters(&b),
                    vec![want.clone()],
                    "{want} at {bpm}, seed {seed}"
                );
                // A compound meter counts its beat in threes; it is not a tempo moved by 3/2.
                assert!(
                    !b.tempo.adjustments.scaled_3_over_2,
                    "{want} at {bpm}, seed {seed} was read as a faster tempo"
                );
                assert!(
                    near(b.tempo.bpm, bpm, 0.01),
                    "{want}: {} for {bpm} quarter notes a minute",
                    b.tempo.bpm
                );
                let (bf, df) = (beat_f(&b, &truth, 1.0), down_f(&b, &truth, 1.0));
                assert!(
                    bf >= 0.9 && df >= 0.9,
                    "{want} at {bpm}: beat F {bf:.2} downbeat F {df:.2}"
                );
                let seg = &b.motion.meter_segments[0];
                let m = meter(n, d);
                assert_eq!(
                    (
                        seg.beats_per_bar,
                        seg.beat_quarter_num,
                        seg.beat_quarter_den
                    ),
                    (m.beats_per_bar, m.beat_q.0 as u16, m.beat_q.1 as u16)
                );
                cells += 1;
            }
        }
    }
    println!("{cells} cells of one meter read as made");
}

/// How far each cut between two stretches is from where the truth puts it (s).
fn cut_error(b: &AnalysisBundle, truth: &Truth) -> Vec<f64> {
    b.motion
        .meter_segments
        .iter()
        .skip(1)
        .zip(truth.starts.iter().skip(1))
        .map(|(s, t)| (s.start - t).abs())
        .collect()
}

#[test]
fn four_four_into_seven_four_is_cut_on_its_downbeat() {
    for bpm in [100.0, 120.0] {
        let s = song(vec![stretch(4, 4, 16), stretch(7, 4, 10)], bpm);
        let (b, truth) = bundle(&s, &on());
        assert_eq!(meters(&b), ["4/4", "7/4"], "{bpm}");
        let err = cut_error(&b, &truth);
        assert!(err[0] < 0.1, "the cut is {err:?} s off");
        assert!(near(b.tempo.bpm, bpm, 0.01), "{}", b.tempo.bpm);
        assert!(beat_f(&b, &truth, 1.0) >= 0.9 && down_f(&b, &truth, 1.0) >= 0.9);
    }
}

#[test]
fn four_four_into_seven_eight_keeps_one_quarter_note_tempo() {
    for bpm in [100.0, 120.0] {
        let s = song(vec![stretch(4, 4, 16), stretch(7, 8, 24)], bpm);
        let (b, truth) = bundle(&s, &on());
        assert_eq!(meters(&b), ["4/4", "7/8"], "{bpm}");
        assert!(cut_error(&b, &truth)[0] < 0.1);
        // The song's tempo is the quarter note's, the same before the cut, across it and after it.
        assert!(near(b.tempo.bpm, bpm, 0.005), "{} for {bpm}", b.tempo.bpm);
        let local = local_bpms(&b);
        assert!(
            local.iter().all(|&l| near(l, bpm, 0.02)),
            "a local tempo left {bpm}: {:?}",
            local
                .iter()
                .filter(|&&l| !near(l, bpm, 0.02))
                .collect::<Vec<_>>()
        );
        // The 7/8's beats are eighth notes: half a quarter note each.
        let seg = &b.motion.meter_segments[1];
        assert_eq!((seg.beat_quarter_num, seg.beat_quarter_den), (1, 2));
        assert!(beat_f(&b, &truth, 1.0) >= 0.9 && down_f(&b, &truth, 1.0) >= 0.9);
    }
}

#[test]
fn three_four_into_five_four_and_four_four_into_nine_eight_are_cut_where_they_change() {
    for (first, second, bpm) in [
        ((3, 4, 20), (5, 4, 12), 110.0),
        ((4, 4, 14), (9, 8, 12), 120.0),
    ] {
        let s = song(
            vec![
                stretch(first.0, first.1, first.2),
                stretch(second.0, second.1, second.2),
            ],
            bpm,
        );
        let (b, truth) = bundle(&s, &on());
        assert_eq!(
            meters(&b),
            [
                format!("{}/{}", first.0, first.1),
                format!("{}/{}", second.0, second.1)
            ]
        );
        assert!(
            cut_error(&b, &truth)[0] < 0.1,
            "{:?}",
            cut_error(&b, &truth)
        );
        assert!(near(b.tempo.bpm, bpm, 0.01), "{}", b.tempo.bpm);
    }
}

#[test]
fn a_pickup_before_the_first_downbeat_is_beats_of_the_bar_before() {
    let mut s = song(vec![stretch(5, 4, 20)], 120.0);
    s.pickup_quarters = 2.0;
    let (b, truth) = bundle(&s, &on());
    assert_eq!(meters(&b), ["5/4"]);
    let beats = &b.motion.beats;
    // Beats before the first downbeat have bar -1 and the last positions of the bar.
    let first_down = beats.iter().position(|x| x.pos == 0).expect("a downbeat");
    assert!(first_down >= 1, "the pickup has beats");
    assert!(
        beats[..first_down]
            .iter()
            .all(|x| x.bar == -1 && x.pos >= 1)
    );
    assert!(
        (beats[first_down].t - truth.downbeats[0]).abs() < 0.1,
        "first downbeat at {} for {}",
        beats[first_down].t,
        truth.downbeats[0]
    );
    assert!(beat_f(&b, &truth, 0.0) >= 0.9);
}

#[test]
fn bars_count_up_by_one_at_every_downbeat_and_positions_stay_in_the_bar() {
    for s in [
        song(
            vec![stretch(4, 4, 16), stretch(7, 8, 24), stretch(3, 4, 20)],
            120.0,
        ),
        song(vec![stretch(7, 4, 14), stretch(5, 8, 32)], 110.0),
    ] {
        let (b, _) = bundle(&s, &on());
        let segs = &b.motion.meter_segments;
        assert!(segs.len() >= 2, "{:?}", meters(&b));
        let mut prev = None::<i64>;
        for x in &b.motion.beats {
            let seg = segs.iter().rev().find(|g| g.start <= x.t).unwrap();
            assert!(x.pos >= 0 && x.pos < i64::from(seg.beats_per_bar));
            if let Some(bar) = prev {
                assert_eq!(x.bar, if x.pos == 0 { bar + 1 } else { bar });
            }
            prev = Some(x.bar);
        }
        // Every segment after the first starts on a downbeat, and they cover the song with no gap.
        for g in segs.iter().skip(1) {
            assert!(b.motion.beats.iter().any(|x| x.pos == 0 && x.t == g.start));
        }
        assert_eq!(segs[0].start, 0.0);
        assert_eq!(segs.last().unwrap().end, b.duration);
        assert!(segs.windows(2).all(|w| w[0].end == w[1].start));
    }
}

/// A song at `bpm` quarter notes a minute in `num`/4 whose kick and snare fall every dotted
/// quarter (a 3-over-2 cross-rhythm), with a hat of level `hat` on every quarter: at 192 the
/// baseline reads it as 128 beats a minute.
fn cross_song(num: u32, bpm: f64, hat: f64) -> Song {
    let bars = (30.0 / (f64::from(num) * 60.0 / bpm)).ceil() as usize + 1;
    song(cross_stretches(num, bars, hat), bpm)
}

/// `bars` one-bar stretches of `num`/4 with the kick and snare every dotted quarter, a hat of
/// level `hat` on every quarter.
fn cross_stretches(num: u32, bars: usize, hat: f64) -> Vec<Stretch> {
    let bar_q = f64::from(num);
    let mut stretches = vec![];
    let (mut k, mut t) = (0usize, 0.0);
    for b in 0..bars {
        let lo = b as f64 * bar_q;
        let mut h: Hits = vec![];
        while t < lo + bar_q - 1e-9 {
            h.push((
                t - lo,
                if k % 2 == 0 { Inst::Kick } else { Inst::Snare },
                1.0,
            ));
            k += 1;
            t += 1.5;
        }
        h.extend((0..num).map(|i| (f64::from(i), Inst::Hat, hat)));
        stretches.push(stretch_with(num, 4, 1, h));
    }
    stretches
}

#[test]
fn a_192_bpm_song_read_as_128_is_moved_by_three_halves() {
    for (num, hat) in [(4u32, 0.3), (4, 1.0), (3, 1.0), (3, 1.5)] {
        let s = cross_song(num, 192.0, hat);
        let (pcm, truth) = render(&s);
        // The baseline of the 3/2 move: the grid without the slow parity candidate (see `on`).
        let off = Params {
            slow_parity_ratio: f64::INFINITY,
            ..Params::default()
        };
        let base = back_bundle_with(&front_with(&pcm, &off), None, &off);
        assert!(
            near(base.tempo.bpm, 128.0, 0.02),
            "{num}/4 hat {hat}: the baseline reads {}",
            base.tempo.bpm
        );
        let (b, _) = bundle(&s, &on());
        assert!(
            near(b.tempo.bpm, 192.0, 0.01),
            "{num}/4 hat {hat}: {}",
            b.tempo.bpm
        );
        assert!(b.tempo.adjustments.scaled_3_over_2, "{num}/4 hat {hat}");
        assert_eq!(meters(&b), [format!("{num}/4")]);
        assert!(beat_f(&b, &truth, 1.0) >= 0.9, "{num}/4 hat {hat}");
    }
}

/// The song is read as the baseline reads it: the same meters, tempo, beats and bars.
fn keeps_the_baseline(name: &str, s: &Song) {
    let (pcm, _) = render(s);
    let front = front_with(&pcm, &Params::default());
    let base = back_bundle_with(&front, None, &Params::default());
    let got = back_bundle_with(&front, None, &on());
    got.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(meters(&got), meters(&base), "{name}");
    assert!(
        !got.tempo.adjustments.scaled_3_over_2,
        "{name} was moved by 3/2"
    );
    assert!(
        near(got.tempo.bpm, base.tempo.bpm, 0.01),
        "{name}: {} for {}",
        got.tempo.bpm,
        base.tempo.bpm
    );
    assert_eq!(got.motion.beats, base.motion.beats, "{name}");
}

/// `hits` and a hat on every eighth of a bar of `eighths`.
fn with_hats(mut hits: Hits, eighths: u32) -> Hits {
    hits.extend((0..eighths).map(|i| (f64::from(i) * 0.5, Inst::Hat, 0.25)));
    hits
}

#[test]
fn ordinary_music_is_left_as_the_baseline_reads_it() {
    for (name, num, bpm, bars) in [
        ("4/4 rock 120", 4, 120.0, 24),
        ("3/4 waltz 120", 3, 120.0, 28),
        ("4/4 128", 4, 128.0, 30),
        ("3/4 128", 3, 128.0, 40),
        ("4/4 fast 175", 4, 175.0, 40),
        ("3/4 fast 180", 3, 180.0, 56),
    ] {
        keeps_the_baseline(name, &song(vec![stretch(num, 4, bars)], bpm));
    }
}

#[test]
fn a_hemiola_a_clave_a_tresillo_and_a_shuffle_are_not_odd_meters_or_a_faster_tempo() {
    // 3/4 hemiola: the accents fall every two quarters across two bars of three.
    let a: Hits = vec![(0.0, Inst::Kick, 1.0), (2.0, Inst::Snare, 1.0)];
    let b: Hits = vec![(1.0, Inst::Kick, 1.0)];
    let mut hemiola = vec![];
    for _ in 0..16 {
        hemiola.push(stretch_with(3, 4, 1, with_hats(a.clone(), 6)));
        hemiola.push(stretch_with(3, 4, 1, with_hats(b.clone(), 6)));
    }
    keeps_the_baseline("3/4 hemiola", &song(hemiola, 120.0));
    // 3-2 son clave over two bars of 4/4, the kick steady on 1 and 3.
    let c3: Hits = vec![
        (0.0, Inst::Snare, 1.0),
        (1.5, Inst::Snare, 1.0),
        (3.0, Inst::Snare, 1.0),
        (0.0, Inst::Kick, 0.8),
        (2.0, Inst::Kick, 0.8),
    ];
    let c2: Hits = vec![
        (1.0, Inst::Snare, 1.0),
        (2.0, Inst::Snare, 1.0),
        (0.0, Inst::Kick, 0.8),
        (2.0, Inst::Kick, 0.8),
    ];
    let mut clave = vec![];
    for _ in 0..8 {
        clave.push(stretch_with(4, 4, 1, with_hats(c3.clone(), 8)));
        clave.push(stretch_with(4, 4, 1, with_hats(c2.clone(), 8)));
    }
    keeps_the_baseline("4/4 3-2 clave", &song(clave, 110.0));
    // A tresillo (3-3-2) every bar.
    let t: Hits = vec![
        (0.0, Inst::Kick, 1.0),
        (1.5, Inst::Kick, 0.9),
        (3.0, Inst::Kick, 0.9),
        (1.0, Inst::Snare, 0.9),
        (3.0, Inst::Snare, 0.6),
    ];
    keeps_the_baseline(
        "4/4 tresillo",
        &song(vec![stretch_with(4, 4, 20, with_hats(t, 8))], 120.0),
    );
    // A shuffle: swung eighths (the second at two thirds of the beat), kick on 1 and 3, snare on
    // 2 and 4.
    let mut sh: Hits = vec![
        (0.0, Inst::Kick, 1.0),
        (2.0, Inst::Kick, 0.8),
        (1.0, Inst::Snare, 1.0),
        (3.0, Inst::Snare, 1.0),
    ];
    for i in 0..4 {
        sh.push((f64::from(i), Inst::Hat, 0.35));
        sh.push((f64::from(i) + 2.0 / 3.0, Inst::Hat, 0.25));
    }
    keeps_the_baseline(
        "4/4 shuffle 100",
        &song(vec![stretch_with(4, 4, 24, sh)], 100.0),
    );
}

#[test]
fn with_the_switch_off_the_analysis_is_the_baseline_to_the_byte() {
    let s = song(vec![stretch(4, 4, 12), stretch(7, 8, 20)], 120.0);
    let (pcm, _) = render(&s);
    let off = Params::default();
    assert!(!off.enable_odd_meter);
    let front = front_with(&pcm, &off);
    // The numbers of the search do nothing with the switch off.
    let moved = Params {
        odd_margin: 0.0,
        odd_min_contrast: 0.0,
        odd_switch_penalty: 0.0,
        odd_support_ratio: 0.0,
        odd_triplet_acf_ratio: 0.01,
        odd_triplet_margin: -1.0,
        ..off.clone()
    };
    assert_eq!(
        serde_json::to_vec(&back_with(&front, None, &off)).unwrap(),
        serde_json::to_vec(&back_with(&front, None, &moved)).unwrap()
    );
    assert_eq!(
        serde_json::to_vec(&back_bundle_with(&front, None, &off)).unwrap(),
        serde_json::to_vec(&back_bundle_with(&front, None, &moved)).unwrap()
    );
    let b = back_bundle_with(&front, None, &off);
    assert_eq!(b.motion.meter_segments.len(), 1);
    assert_eq!(b.motion.meter_segments[0].beat_quarter_num, 1);
    assert!(!b.tempo.adjustments.scaled_3_over_2);
}

#[test]
fn the_chart_and_the_bundle_of_one_analysis_agree_with_the_switch_on() {
    let s = song(vec![stretch(4, 4, 16), stretch(7, 8, 24)], 120.0);
    let (pcm, _) = render(&s);
    let p = on();
    let front = front_with(&pcm, &p);
    let chart = back_with(&front, None, &p);
    let b = back_bundle_with(&front, None, &p);
    assert_eq!(b.to_chart().beats, chart.beats);
    assert_eq!(b.to_chart().tempo, chart.tempo);
    b.validate().unwrap();
}

#[test]
fn four_four_and_three_four_change_into_each_other_at_one_quarter_note_tempo() {
    for (a, b_, bars_a, bars_b) in [(4u32, 3u32, 20usize, 28usize), (3, 4, 28, 20)] {
        let s = song(vec![stretch(a, 4, bars_a), stretch(b_, 4, bars_b)], 120.0);
        let (b, truth) = bundle(&s, &on());
        assert_eq!(
            meters(&b),
            [format!("{a}/4"), format!("{b_}/4")],
            "{a} into {b_}"
        );
        let cut = b.motion.meter_segments[1].start;
        assert!(
            (cut - truth.starts[1]).abs() < 0.1,
            "{a} into {b_}: cut at {cut}, truth {}",
            truth.starts[1]
        );
        assert!(
            near(b.tempo.bpm, 120.0, 0.01),
            "{a} into {b_}: {}",
            b.tempo.bpm
        );
        assert!(!b.tempo.adjustments.scaled_3_over_2);
        assert!(down_f(&b, &truth, 1.0) >= 0.9, "{a} into {b_}");
    }
}

#[test]
fn isolated_accents_a_beat_and_a_half_apart_do_not_move_a_128_bpm_song_to_192() {
    // A 4/4 song at 128 with a stretch of 3-over-2 accents in the middle: the whole song's
    // coherent reading is 1.0x, however the accents of that stretch fall.
    let mut st = vec![stretch(4, 4, 14)];
    st.extend(cross_stretches(4, 8, 0.3));
    st.push(stretch(4, 4, 14));
    let (b, _) = bundle(&song(st, 128.0), &on());
    assert!(!b.tempo.adjustments.scaled_3_over_2);
    assert!(near(b.tempo.bpm, 128.0, 0.02), "{}", b.tempo.bpm);
}

/// What the analysis does with what is not music: it never fails and its bundle is valid.
#[test]
fn silence_short_songs_cut_prefixes_and_extreme_numbers_are_safe_with_the_switch_on() {
    let p = on();
    for secs in [1usize, 3, 7, 12] {
        let pcm = vec![0.0f32; secs * 22050];
        back_bundle_with(&front_with(&pcm, &p), None, &p)
            .validate()
            .unwrap_or_else(|e| panic!("{secs} s of silence: {e}"));
    }
    // A song shorter than 32 beats (7 s at 120).
    bundle(&song(vec![stretch(7, 8, 4)], 120.0), &p);
    // A prefix of a song with a change of meter: every cut is a valid bundle.
    let (pcm, _) = render(&song(vec![stretch(4, 4, 16), stretch(7, 8, 24)], 120.0));
    let front = front_with(&pcm, &p);
    for share in [0.2, 0.37, 0.5, 0.64, 0.8, 0.95, 1.0] {
        let n = (pcm.len() as f64 * share) as usize;
        back_bundle_with(&front, Some(n), &p)
            .validate()
            .unwrap_or_else(|e| panic!("a prefix of {share}: {e}"));
    }
    // Numbers at the edge of what `Params::validate` allows.
    let (pcm, _) = render(&song(vec![stretch(5, 4, 16), stretch(7, 8, 20)], 150.0));
    for q in [
        Params {
            odd_triplet_acf_ratio: 0.01,
            odd_triplet_margin: -100.0,
            odd_support_ratio: 0.0,
            odd_margin: 0.0,
            odd_min_contrast: 0.0,
            odd_switch_penalty: 0.0,
            ..on()
        },
        Params {
            odd_support_ratio: 1.0,
            odd_margin: 100.0,
            odd_min_contrast: 100.0,
            odd_switch_penalty: 100.0,
            odd_triplet_margin: 100.0,
            ..on()
        },
    ] {
        q.validate().expect("legal numbers");
        back_bundle_with(&front_with(&pcm, &q), None, &q)
            .validate()
            .unwrap_or_else(|e| panic!("{q:?}: {e}"));
    }
}
