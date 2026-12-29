//! The clock of the dance. It counts bounces and goes on evenly whatever happens: beats and drums
//! only make it run a little faster or slower until the hand lands on them. So the hand never
//! jumps, also not in another place of the song or when its beats become known.

use crate::music::Music;

/// From this tempo on the hand bounces on every second beat, and on every one again below that.
const FAST: f64 = 140.0;
const FAST_NO_MORE: f64 = 130.0;
/// How fast it gets used to another tempo, and to being behind or ahead, a second.
const TURNS_TO: f64 = 4.0;
const HURRIES: f64 = 12.0;
/// How much of a second it catches up in a second with what it is behind, and by how much of its
/// own pace it gets slower or faster for that at most.
const PULL: f64 = 3.5;
const SLOWER: f64 = 0.30;
const FASTER: f64 = 0.45;
/// How many bounces there are in a second where only drums are heard: at first, at least and most.
const FREE: f64 = 1.75;
const FREE_RANGE: [f64; 2] = [1.45, 2.1];
/// A drum that hits this hard is one to land on, from 0 to 1. The next one counts after this time,
/// in seconds.
const HIT: f32 = 0.35;
const APART: f64 = 0.2;
/// How much of the way to a drum it goes, and how much the pace learns from that.
const DRAWN: f64 = 0.45;
const LEARNS: f64 = 0.12;
/// The strength of a hit falls to a third in this time, in seconds.
const RINGS: f64 = 0.06;
/// How much a kick, a snare and a hat say about where to land.
const WEIGHTS: [f32; 3] = [1.0, 0.9, 0.5];
/// A jump of the song by more than this is another place in it, in seconds.
const JUMP: f64 = 0.7;
/// Another song has begun when it jumps back to before this time, in seconds.
const BEGINS: f64 = 5.0;

#[derive(Clone, Copy, Debug)]
pub struct Lap {
    /// The bounces so far. The hand is down at the whole numbers.
    pub clock: f64,
    /// How many there are in a second now, without what it catches up.
    pub pace: f64,
    /// It bounces on every second beat.
    halves: bool,
    /// How far the last drums are ahead of it, in bounces, and how much faster it goes for that
    /// now, in bounces a second.
    ahead: f64,
    hurry: f64,
    /// The time of the song at the last signal, the last drum that counted, and what still rang.
    heard: f64,
    drum: f64,
    ringing: [f32; 3],
}

impl Default for Lap {
    fn default() -> Self {
        Self {
            clock: 0.0,
            pace: FREE,
            halves: false,
            ahead: 0.0,
            hurry: 0.0,
            heard: 0.0,
            drum: f64::NEG_INFINITY,
            ringing: [0.0; 3],
        }
    }
}

/// How far the nearest whole bounce is from `bounces`, from -0.5 to 0.5.
fn from_whole(bounces: f64) -> f64 {
    bounces - bounces.round()
}

impl Lap {
    /// Hears the drums of music that has no beats, as it was `age` seconds ago. Returns whether
    /// another song has begun.
    pub fn hear(&mut self, music: &Music, age: f64) -> bool {
        let passed = music.song_time - self.heard;
        self.heard = music.song_time;
        let rung = self.ringing;
        self.ringing = music.strikes;
        if !(0.0..JUMP).contains(&passed) {
            self.drum = f64::NEG_INFINITY;
            return passed < 0.0 && music.song_time < BEGINS;
        }
        let rings = (-passed / RINGS).exp() as f32;
        let hit = (0..3)
            .map(|band| (music.strikes[band] - rung[band] * rings) * WEIGHTS[band])
            .fold(0.0, f32::max);
        if hit >= HIT && music.song_time - self.drum >= APART {
            self.drum = music.song_time;
            let behind = -from_whole(self.clock - age * self.pace);
            let weight = f64::from(hit.min(1.0));
            self.ahead = behind * DRAWN * weight;
            let [least, most] = FREE_RANGE;
            self.pace = (self.pace * (1.0 + behind * LEARNS * weight)).clamp(least, most);
        }
        false
    }

    /// Lets `dt` seconds pass. Where the beats are known, `beats` are their clock after that, how
    /// many of them have passed in the bar then, and the music.
    pub fn advance(&mut self, dt: f64, beats: Option<(f64, f64, &Music)>) {
        if let Some((clock, in_bar, music)) = beats {
            let fast = if self.halves { FAST_NO_MORE } else { FAST };
            self.halves = music.tempo >= fast && music.meter.rem_euclid(2.0) < 0.01;
            let (goal, tempo) = if self.halves {
                // The beats that count are those of the bar.
                let odd = (clock - in_bar).round().rem_euclid(2.0);
                ((clock - odd) * 0.5, music.tempo * 0.5)
            } else {
                (clock, music.tempo)
            };
            self.pace += (tempo / 60.0 - self.pace) * (1.0 - (-TURNS_TO * dt).exp());
            self.ahead = from_whole(goal - self.clock - self.pace * dt);
        }
        let hurry = (self.ahead * PULL).clamp(-SLOWER * self.pace, FASTER * self.pace);
        self.hurry += (hurry - self.hurry) * (1.0 - (-HURRIES * dt).exp());
        self.ahead -= self.hurry * dt;
        self.clock += (self.pace + self.hurry) * dt;
    }

    /// Lands on the next beat at once. This is for a hand that does not move yet.
    pub fn restart(&mut self) {
        self.clock += self.ahead;
        self.ahead = 0.0;
        self.hurry = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 60.0;

    fn beats(tempo: f64) -> Music {
        Music {
            tempo,
            ..Music::default()
        }
    }

    #[test]
    fn it_lands_on_the_beats_and_never_jumps_to_get_there() {
        for tempo in [70.0, 100.0, 128.0, 174.0] {
            let music = beats(tempo);
            let mut lap = Lap {
                clock: 0.37,
                ..Lap::default()
            };
            let mut beat = 0.0;
            for i in 0..1200 {
                // In the middle it is another place of the song.
                beat += tempo / 60.0 * DT + if i == 600 { 1.45 } else { 0.0 };
                let before = lap.clock;
                lap.advance(DT, Some((beat, beat.rem_euclid(4.0), &music)));
                let pace = (lap.clock - before) / DT;
                assert!(pace > lap.pace * 0.69 && pace < lap.pace * 1.46, "{pace}");
                if i % 600 > 300 {
                    let bounces = if tempo > FAST { beat * 0.5 } else { beat };
                    assert!(from_whole(bounces - lap.clock).abs() < 0.03, "{tempo}");
                }
            }
        }
    }

    #[test]
    fn drums_draw_it_to_them() {
        for every in [0.5, 0.57, 0.65] {
            let mut lap = Lap::default();
            let mut off = Vec::new();
            let mut ring = 0.0f64;
            let mut next = 0.2;
            for i in 0..1800 {
                let time = f64::from(i) * DT;
                ring *= (-DT / RINGS).exp();
                if time >= next {
                    ring = 1.0;
                    next += every;
                    off.push(from_whole(lap.clock).abs());
                }
                let music = Music {
                    song_time: time,
                    strikes: [ring as f32, 0.0, 0.0],
                    ..Music::default()
                };
                if i % 3 == 0 {
                    lap.hear(&music, 0.0);
                }
                lap.advance(DT, None);
            }
            let late = &off[off.len() - 20..];
            let mean = late.iter().sum::<f64>() / late.len() as f64;
            assert!(mean < 0.1, "{every}: {mean}");
        }
    }

    #[test]
    fn it_goes_on_without_drums() {
        let mut lap = Lap::default();
        (0..600).for_each(|_| lap.advance(DT, None));
        assert!((lap.clock - 10.0 * FREE).abs() < 0.01);
    }

    #[test]
    fn only_the_beginning_of_a_song_is_another_song() {
        let mut lap = Lap::default();
        let mut hear = |song_time| {
            let music = Music {
                song_time,
                ..Music::default()
            };
            lap.hear(&music, 0.0)
        };
        assert!(!hear(0.1) && !hear(90.0) && !hear(40.0));
        assert!(hear(0.0));
    }
}
