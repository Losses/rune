//! Whether what is seen of the dance goes with the music.

use hand_puppet::dancer::Dancer;
use hand_puppet::music::Music;
use hand_puppet::style::Style;

const FPS: usize = 60;
const DT: f64 = 1.0 / FPS as f64;

/// What was seen in every frame: whether a gesture was on, and where the palm and the tips of the
/// fingers are, in millimetres.
struct Dance {
    gestures: Vec<bool>,
    places: Vec<[f32; 4]>,
}

/// Lets a hand dance. It hears `music` 20 times a second and always one frame late.
fn dance(seconds: usize, music: impl Fn(f64) -> Music) -> Dance {
    let mut dancer = Dancer::new(Style::Toon, 7);
    let mut seen = Dance {
        gestures: Vec::new(),
        places: Vec::new(),
    };
    for i in 0..seconds * FPS {
        if i % 3 == 1 {
            dancer.hear(&music((i - 1) as f64 * DT), DT);
        }
        dancer.advance(DT);
        let puppet = &dancer.puppet;
        let palm = puppet.hands[puppet.lead].bones.palm();
        let tips = palm.at - palm.z * 0.1;
        seen.gestures.push(!dancer.is_free());
        let place = [palm.at.x, palm.at.y, tips.x, tips.y];
        seen.places.push(place.map(|v| v * 1000.0));
    }
    seen
}

impl Dance {
    /// The frames in which the palm turns round on the right side, or on the left one where `way` is
    /// -1.
    fn turns(&self, way: f32) -> Vec<usize> {
        const AROUND: usize = 9;
        (AROUND..self.places.len() - AROUND)
            .filter(|&i| {
                let around = self.places[i - AROUND..=i + AROUND]
                    .iter()
                    .map(|place| place[0] * way);
                let low = around.clone().fold(f32::MAX, f32::min);
                let high = around.clone().fold(f32::MIN, f32::max);
                let first = around.clone().position(|x| x == high) == Some(AROUND);
                first && high - low > 2.0 && !self.gestures[i]
            })
            .collect()
    }

    /// The largest change of the speed from one frame to the next, in millimetres a frame.
    fn jolt(&self, gestures: bool) -> f32 {
        let of = |w: &[[f32; 4]]| {
            let along = |k: usize| (w[2][k] - 2.0 * w[1][k] + w[0][k]).abs();
            (0..4).map(along).fold(0.0, f32::max)
        };
        self.places
            .windows(3)
            .zip(&self.gestures[1..])
            .skip(FPS)
            .filter(|(_, on)| **on == gestures)
            .map(|(w, _)| of(w))
            .fold(0.0, f32::max)
    }
}

/// Music with beats. The band gets a little faster and slower.
fn beats(tempo: f64, energy: f32) -> impl Fn(f64) -> Music {
    move |t| {
        let clock = clock(tempo, t);
        Music {
            playing: true,
            tempo,
            clock,
            in_bar: clock.rem_euclid(4.0),
            energy,
            audible: 1.0,
            song_time: t,
            ..Music::default()
        }
    }
}

fn clock(tempo: f64, t: f64) -> f64 {
    t * tempo / 60.0 + 0.15 * (t * 0.5).sin()
}

/// Music that nobody has analysed, with a drum at each of `hits`.
fn drums(hits: &[f64], energy: f32) -> impl Fn(f64) -> Music {
    move |t| {
        let last = hits.partition_point(|hit| *hit <= t);
        let since = last.checked_sub(1).map_or(f64::INFINITY, |i| t - hits[i]);
        Music {
            playing: true,
            steady: false,
            song_time: t,
            strikes: [(-since / 0.06).exp() as f32, 0.0, 0.0],
            energy,
            audible: 1.0,
            ..Music::default()
        }
    }
}

const TEMPOS: [(f64, f32); 5] = [
    (72.0, 0.2),
    (97.0, 0.5),
    (124.0, 0.5),
    (128.0, 0.9),
    (174.0, 0.7),
];

#[test]
fn the_hand_turns_on_the_beats() {
    for (tempo, energy) in TEMPOS {
        let dance = dance(120, beats(tempo, energy));
        let sides = [dance.turns(1.0), dance.turns(-1.0)];
        let near = |t: f64| {
            let is_near = |i: &usize| (*i as f64 * DT - t).abs() < 0.07;
            sides.iter().any(|side| side.iter().any(is_near))
        };
        // It is on one side as often as on the other one.
        assert!(sides[0].len().abs_diff(sides[1].len()) < 6);
        // Fast songs are danced at half the pace.
        let every = if tempo > 140.0 { 2 } else { 1 };
        let share = |off: f64| {
            let (mut on, mut all) = (0, 0);
            for i in FPS * 4..FPS * 118 {
                let at = |i: usize| (clock(tempo, i as f64 * DT) / f64::from(every) - off).floor();
                let around = &dance.gestures[i - FPS / 2..i + FPS / 2];
                if at(i) != at(i - 1) && !around.contains(&true) {
                    all += 1;
                    on += usize::from(near(i as f64 * DT));
                }
            }
            assert!(all > 20, "{tempo}: {all}");
            on as f64 / f64::from(all)
        };
        let (on, between) = (share(0.0), share(0.25));
        assert!(on > 0.85 && between < 0.35, "{tempo}: {on} and {between}");
    }
}

#[test]
fn the_hand_never_jerks_and_never_stops() {
    let hits: Vec<f64> = (0..200)
        .scan(0.3, |t, i| {
            *t += 0.35 + 0.1 * f64::from((i * 7) % 5);
            Some(*t)
        })
        .collect();
    let mut dances: Vec<Dance> = TEMPOS
        .iter()
        .map(|&(tempo, energy)| dance(100, beats(tempo, energy)))
        .collect();
    dances.extend([0.2, 0.5, 0.9].map(|energy| dance(100, drums(&hits, energy))));
    // The beats become known in the middle of the song, or the song goes on in another place.
    dances.push(dance(40, |t| {
        if t < 20.3 {
            drums(&hits, 0.5)(t)
        } else {
            beats(124.0, 0.5)(t)
        }
    }));
    dances.push(dance(40, |t| {
        beats(124.0, 0.5)(if t < 20.3 { t } else { t + 77.7 })
    }));
    for (i, dance) in dances.iter().enumerate() {
        let (free, busy) = (dance.jolt(false), dance.jolt(true));
        assert!(free < 2.5 && busy < 4.5, "dance {i}: {free} and {busy} mm");
        // While it only waves there is no second in which it does not go across.
        for start in (FPS * 2..dance.places.len() - FPS).step_by(FPS / 2) {
            if dance.gestures[start - FPS..start + FPS].contains(&true) {
                continue;
            }
            let of = dance.places[start..start + FPS].iter().map(|p| p[0]);
            let (low, high) = of.fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
            assert!(high - low > 15.0, "dance {i} stands still at {start}");
        }
    }
}

#[test]
fn a_quiet_song_is_danced_from_its_first_second() {
    for (tempo, _) in TEMPOS {
        let loud = beats(tempo, 0.0);
        let dance = dance(20, |t| Music {
            audible: 0.0,
            ..loud(t)
        });
        for (second, places) in dance.places.chunks(FPS).enumerate() {
            let across = places.iter().map(|place| place[0]);
            let low = across.clone().fold(f32::MAX, f32::min);
            let high = across.fold(f32::MIN, f32::max);
            assert!(high - low > 12.0, "{tempo}: {} in {second}", high - low);
        }
    }
}

#[test]
fn the_hand_lands_on_the_drums_when_nobody_knows_the_beats() {
    for every in [0.5, 0.6] {
        let hits: Vec<f64> = (0..240).map(|i| 0.3 + f64::from(i) * every).collect();
        let dance = dance(100, drums(&hits, 0.5));
        let landings = [dance.turns(1.0), dance.turns(-1.0)].concat();
        assert!(landings.len() > 80, "{every}: {}", landings.len());
        let off = |i: usize| {
            let at = (i as f64 * DT - 0.3) / every;
            (at - at.round()).abs() * every
        };
        let on = landings.iter().filter(|i| off(**i) < 0.1).count();
        assert!(
            on * 10 > landings.len() * 7,
            "{every}: {on} of {}",
            landings.len()
        );
    }
}
