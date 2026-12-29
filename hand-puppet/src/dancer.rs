//! Decides what the hand does to the music. It waves with every beat, and that is all it does most
//! of the time. Now and then there is a gesture that suits how lively the section of the song is. It
//! comes on the first beat of a section or of a phrase, and begins so early that its snap or throw
//! falls on that beat. Where nobody knows the beats it begins with a bounce.

use std::cmp::Ordering;
use std::collections::VecDeque;

use crate::acts::{Act, accents};
use crate::arms::{Arm, REST};
use crate::groove::{self, Pulse};
use crate::lap::Lap;
use crate::music::{Music, Next};
use crate::puppet::Puppet;
use crate::script::off;
use crate::style::Style;
use crate::timing::Course;

/// How lively a section is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Mood {
    Soft,
    Lively,
    Wild,
}

impl Mood {
    const LIVELY_FROM: f32 = 0.34;
    const WILD_FROM: f32 = 0.72;

    fn of(energy: f32) -> Self {
        if energy >= Self::WILD_FROM {
            Self::Wild
        } else if energy >= Self::LIVELY_FROM {
            Self::Lively
        } else {
            Self::Soft
        }
    }

    /// The gestures that suit it. They take turns.
    fn gestures(self) -> [Act; 2] {
        match self {
            Self::Soft => [Act::RideWave, Act::DanceSnaps],
            Self::Lively => [Act::DanceSnaps, Act::Stroll],
            Self::Wild => [Act::DanceHorns, Act::Stroll],
        }
    }
}

/// For the time between two songs.
const BORED: &[Act] = &[Act::Drum, Act::Shrug, Act::Beckon, Act::Ripple];

/// How far the energy has to go past the border of a mood in the middle of a section.
const SURE: f32 = 0.07;
/// A song that is on one of its first beats has just begun.
const SONG_BEGINS: f64 = 8.0;
/// So many bars are a phrase.
const PHRASE: f64 = 8.0;
/// The hand only waves for so long after the music began and after every gesture, in seconds.
const ONLY_WAVES: f64 = 60.0;
/// The first beat of a wild section may have its gesture so much earlier, in seconds.
const EAGER: f64 = 30.0;
/// The next gesture is planned so long before its beat, in seconds.
const PLANNED: f64 = 5.0;
/// Between two things that a bored hand does are so many seconds.
const FIDGETS: [f64; 2] = [60.0, 150.0];
/// The music has stopped when nothing was heard for so long, in seconds.
const SILENT_AFTER: f64 = 1.5;
/// A pause between two songs is shorter than this.
const STOPPED_AFTER: f64 = 0.7;
/// After so much silence the hand takes a nap.
const TIRED_AFTER: f64 = 240.0;
/// How long a nap is that somebody asked for while there is music.
const NAP: f64 = 60.0;
/// How much of its way the hand still goes where a song is as quiet as it gets.
const QUIET: f32 = 0.65;
/// How the hand lies while it naps, seen from how it rests.
const LYING: Arm = [-25.0, 36.0, 0.0, -60.0, 0.0, 40.0, -20.0, 0.0];

/// Random numbers.
#[derive(Clone, Copy, Debug)]
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n.max(1) as u64) as usize
    }

    fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.below(1000) as f64 / 1000.0
    }
}

/// An act that is going to begin, and how it goes with the beats.
#[derive(Clone, Debug)]
struct Plan {
    act: Act,
    course: Course,
}

/// The act that is on, how it goes with the beats, and the time of the puppet when it began.
#[derive(Clone, Debug)]
struct InStep {
    course: Course,
    began: f64,
}

/// The puppet and what it makes of the music.
pub struct Dancer {
    pub puppet: Puppet,
    /// Only to find out how long acts take.
    rehearsal: Puppet,
    dice: Dice,
    music: Music,
    /// The clock of its bounces.
    lap: Lap,
    /// Seconds since the dancer was made, since it heard of the music, and since the music plays
    /// or does not play.
    now: f64,
    heard: f64,
    turned: f64,
    /// The clock of the beats between two signals.
    clock: f64,
    in_bar: f64,
    plan: Option<Plan>,
    in_step: Option<InStep>,
    /// The acts that somebody asked for, in their order. The first one is on.
    asked: VecDeque<Act>,
    mood: Mood,
    /// The first beat of the section that is on.
    section: f64,
    /// How many gestures there were in each mood so far.
    gestures: [usize; 3],
    /// Until then the hand only waves, in seconds.
    waves_until: f64,
    /// When something is done without music, in seconds.
    fidget: f64,
    /// The hand naps until then.
    nap: Option<f64>,
    /// It is held to wave.
    waves: bool,
    /// How far it moves, and where that is on its way to.
    strength: f32,
    towards: f32,
}

impl Dancer {
    pub fn new(style: Style, seed: u64) -> Self {
        let mut puppet = Puppet::new(style);
        puppet.stay_alone();
        let mut rehearsal = Puppet::new(style);
        rehearsal.stay_alone();
        Self {
            puppet,
            rehearsal,
            dice: Dice::new(seed),
            music: Music::default(),
            lap: Lap::default(),
            now: 0.0,
            heard: f64::NEG_INFINITY,
            turned: 0.0,
            clock: 0.0,
            in_bar: 0.0,
            plan: None,
            in_step: None,
            asked: VecDeque::new(),
            mood: Mood::Lively,
            section: 0.0,
            gestures: [0; 3],
            waves_until: ONLY_WAVES,
            fidget: FIDGETS[0],
            nap: None,
            waves: false,
            strength: 0.0,
            towards: 0.0,
        }
    }

    /// The music as it was `age` seconds ago.
    pub fn hear(&mut self, music: &Music, age: f64) {
        let music = music.after(age);
        self.heard = self.now;
        if music.playing != self.music.playing {
            self.music.playing = music.playing;
            self.music_turned();
        }
        if !music.steady && self.lap.hear(&music, age) {
            self.begin_song();
            self.enter(Mood::of(music.energy));
        }
        let ahead = music.clock - self.clock;
        let elsewhere = music.steady && ahead.abs() > 0.75;
        if elsewhere || music.steady != self.music.steady {
            // Another place in the song or another song.
            if music.clock < SONG_BEGINS && ahead < 0.0 {
                self.begin_song();
            }
            self.clock = music.clock;
            self.plan = None;
            self.in_step = None;
            self.enter(Mood::of(music.energy));
        } else {
            self.clock += ahead * 0.25;
        }
        self.in_bar = music.in_bar - (music.clock - self.clock);
        let coming = self.music.next.filter(|n| n.seconds < 1.0);
        self.music = music;
        if music.cues > 0 {
            let energy = coming.map_or(music.energy, |next| next.energy);
            self.enter(Mood::of(energy));
        }
    }

    /// Another section begins.
    fn enter(&mut self, mood: Mood) {
        self.mood = mood;
        self.section = self.clock - self.in_bar;
    }

    /// Another song begins.
    fn begin_song(&mut self) {
        self.waves_until = self.now + ONLY_WAVES;
    }

    /// Does `act` for somebody who asked for it. It waits until those that were asked for before it
    /// are over, and breaks off what the hand does by itself.
    pub fn play(&mut self, act: Act) {
        self.wake();
        self.asked.push_back(act);
        if self.asked.len() == 1 {
            self.do_as_asked();
        }
    }

    /// Begins with the first of the acts that were asked for.
    fn do_as_asked(&mut self) {
        let Some(&act) = self.asked.front() else {
            return;
        };
        self.plan = None;
        self.in_step = None;
        let took = self.start(act);
        self.waves_until = self.now + took + ONLY_WAVES;
    }

    /// Breaks off what is on and forgets what was asked for.
    pub fn calm(&mut self) {
        self.asked.clear();
        self.in_step = None;
        self.puppet.calm();
    }

    /// Lies down for a while, or until the next song.
    pub fn sleep(&mut self) {
        self.lie_down(if self.music.playing {
            self.now + NAP
        } else {
            f64::INFINITY
        });
    }

    /// Whether music plays, as far as it knows.
    pub fn hears_music(&self) -> bool {
        self.music.playing
    }

    /// Whether nothing but breathing and grooving is to be seen.
    pub fn is_free(&self) -> bool {
        self.puppet.playing().is_none()
    }

    pub fn naps(&self) -> bool {
        self.nap.is_some()
    }

    /// Lets `dt` seconds pass.
    pub fn advance(&mut self, dt: f64) {
        self.now += dt;
        if self.music.playing && self.now - self.heard > SILENT_AFTER {
            self.music.playing = false;
            self.music_turned();
        }
        if self.music.playing {
            if self.music.steady {
                let beats = dt * self.music.tempo / 60.0;
                self.clock += beats;
                self.in_bar += beats;
            }
            let known = (self.clock, self.in_bar, &self.music);
            self.lap.advance(dt, self.music.steady.then_some(known));
            if self.strength < 0.02 {
                self.lap.restart();
            }
        }
        if self.nap.is_some_and(|until| self.now >= until) {
            self.wake();
        }
        if self.is_free() {
            self.in_step = None;
            if self.asked.pop_front().is_some() {
                self.do_as_asked();
            }
        }
        if self.nap.is_none() {
            if self.music.playing {
                self.dance();
            } else {
                self.wait_for_music();
            }
        }
        self.sway(dt);
        self.puppet.advance(dt * self.pace());
    }

    fn music_turned(&mut self) {
        let since = self.now - self.turned;
        self.turned = self.now;
        self.plan = None;
        self.fidget = self.now + self.dice.between(FIDGETS[0], FIDGETS[1]);
        if self.music.playing {
            self.wake();
            if since > 3.0 {
                self.begin_song();
            }
        }
    }

    /// How long a beat takes, or a bounce where nobody knows the beats, in seconds.
    fn beat(&self) -> f64 {
        if self.music.steady {
            60.0 / self.music.tempo
        } else {
            1.0 / self.lap.pace
        }
    }

    fn dance(&mut self) {
        if let Some(plan) = self.plan.take() {
            if self.clock >= plan.course.clock_at(0.0) {
                self.in_step = Some(InStep {
                    course: plan.course,
                    began: self.puppet.time(),
                });
                self.start(plan.act);
            } else {
                self.plan = Some(plan);
            }
            return;
        }
        if !self.is_free() || self.music.audible < 0.05 {
            return;
        }
        if self.music.steady {
            self.gesture();
        } else {
            self.gesture_in_lap();
        }
    }

    /// Lets a gesture begin where the hand lands when it has waved for long enough.
    fn gesture_in_lap(&mut self) {
        if self.now < self.waves_until || self.lap.clock.rem_euclid(1.0) > 0.1 {
            return;
        }
        let act = self.next_gesture(self.mood);
        let took = self.start(act);
        self.gestured(self.mood, took);
    }

    /// Plans a gesture for the first beat of the next section, or of the next phrase when that comes
    /// before it, if the hand has waved for long enough then.
    fn gesture(&mut self) {
        let beat = self.beat();
        let phrase = self.music.meter * PHRASE;
        let phrases = ((self.clock - self.section) / phrase).floor() + 1.0;
        let mut target = self.section + phrases * phrase;
        let mut mood = self.mood;
        let mut from = self.waves_until;
        if let Some(Next { energy, seconds }) = self.music.next {
            let begins = (self.clock + seconds / beat).round();
            // No gesture so shortly before a section that it would take the first beat from it.
            if begins < target + phrase * 0.5 {
                target = begins;
                mood = Mood::of(energy);
                if mood == Mood::Wild && self.mood != Mood::Wild {
                    from -= EAGER;
                }
            }
        }
        let wait = (target - self.clock) * beat;
        if wait > PLANNED || self.now + wait < from {
            return;
        }
        let act = self.next_gesture(mood);
        let course = self.towards(act, target);
        if course.clock_at(0.0) < self.clock {
            return;
        }
        let length = self.length(act);
        self.gestured(mood, wait + length);
        self.plan = Some(Plan { act, course });
    }

    /// The gesture whose turn it is.
    fn next_gesture(&self, mood: Mood) -> Act {
        let gestures = mood.gestures();
        gestures[self.gestures[mood as usize] % gestures.len()]
    }

    /// A gesture is on or planned, and over in so many seconds.
    fn gestured(&mut self, mood: Mood, over_in: f64) {
        self.gestures[mood as usize] += 1;
        self.waves_until = self.now + over_in + ONLY_WAVES;
    }

    /// One of `acts` by chance.
    fn pick(&mut self, acts: &[Act]) -> Act {
        acts[self.dice.below(acts.len())]
    }

    /// How long `act` takes at the tempo of the music, in seconds.
    fn length(&mut self, act: Act) -> f64 {
        self.rehearsal.beat = self.beat();
        self.rehearsal.play(act)
    }

    /// How `act` goes with the beats when its strongest accent, or the first thing it has to say,
    /// falls on the beat `target` and the others on beats or half beats.
    fn towards(&self, act: Act, target: f64) -> Course {
        let all = accents(act);
        let far = |a: f64, b: f64| (a - b).abs();
        let first = match act.hits().first() {
            Some(&hit) => all
                .iter()
                .map(|a| a.0)
                .min_by(|a, b| far(*a, hit).total_cmp(&far(*b, hit)))
                .unwrap_or(hit),
            None => {
                all.iter()
                    .fold((0.0, 0.0), |best, a| if a.1 > best.1 { *a } else { best })
                    .0
            }
        };
        Course::bent(all, first, self.beat()).later(target)
    }

    /// Begins `act` and says how long it takes in seconds.
    fn start(&mut self, act: Act) -> f64 {
        self.puppet.beat = self.beat();
        self.puppet.play(act)
    }

    /// How many seconds of the puppet pass in a second, so that it stays on the beat.
    fn pace(&self) -> f64 {
        let Some(step) = self.in_step.as_ref().filter(|_| self.music.playing) else {
            return 1.0;
        };
        let (goal, seconds) = step.course.at(self.clock);
        let behind = goal - (self.puppet.time() - step.began);
        let pace = seconds / self.beat();
        if behind.abs() > 0.6 {
            return pace;
        }
        pace + (behind * 4.0).clamp(-0.15, 0.15)
    }

    /// Without music it is bored after a while, and then it is tired.
    fn wait_for_music(&mut self) {
        let silent = self.now - self.turned;
        if silent > STOPPED_AFTER && self.in_step.is_some() {
            self.calm();
        }
        if !self.is_free() {
            return;
        }
        if silent > TIRED_AFTER {
            self.lie_down(f64::INFINITY);
        } else if self.now >= self.fidget {
            let act = self.pick(BORED);
            self.start(act);
            self.fidget = self.now + self.dice.between(FIDGETS[0], FIDGETS[1]);
        }
    }

    fn lie_down(&mut self, until: f64) {
        self.plan = None;
        if self.nap.replace(until).is_none() {
            self.calm();
            let lead = self.puppet.lead;
            self.waves = false;
            self.puppet.set_rest(lead, off(REST[lead], LYING));
        }
    }

    fn wake(&mut self) {
        if self.nap.take().is_some() {
            self.puppet.hang(self.puppet.lead);
        }
    }

    /// The hand opens to wave, or is held as always.
    fn wave(&mut self, waves: bool) {
        if self.waves == waves {
            return;
        }
        self.waves = waves;
        let lead = self.puppet.lead;
        if waves {
            let open = &self.puppet.shapes.open;
            self.puppet.hold(lead, groove::HOLD, open, 7.5);
        } else {
            self.puppet.hang(lead);
        }
    }

    /// Moves the hand with the beat.
    fn sway(&mut self, dt: f64) {
        let grooves = self.music.playing && self.nap.is_none();
        if self.is_free() && self.nap.is_none() {
            self.settle();
            self.wave(grooves);
        }
        // It goes on in the quiet beginning of a song too, only not as far.
        let loud = QUIET + (1.0 - QUIET) * self.music.audible.sqrt();
        let lively = (0.70 + 0.45 * self.music.energy) * loud;
        let goal = match self.puppet.playing().map(|p| p.act) {
            _ if !grooves => 0.0,
            None => lively,
            // Hands that touch each other stay where they are.
            Some(act) if act.takes_both() => 0.0,
            // Only the fingers move in these, so the hand goes on.
            Some(Act::Drum | Act::JazzHand) => lively * 0.6,
            // Steps have the beat in them.
            Some(act) if act.is_step() || act.is_held() => lively * 0.2,
            Some(_) => lively * 0.5,
        };
        self.puppet.grooves = goal > 0.1;
        // Eased twice, so that it begins to change gently too.
        let share = (1.0 - (-9.0 * dt).exp()) as f32;
        self.towards += (goal - self.towards) * share;
        self.strength += (self.towards - self.strength) * share;
        let lead = self.puppet.lead;
        self.puppet.hands[lead].swing = groove::swing(&Pulse::at(self.lap.clock), self.strength);
    }

    /// Follows the energy where nobody says when a section begins, and where one changes its mood.
    fn settle(&mut self) {
        let (energy, mood) = (self.music.energy, self.mood);
        let sure = match Mood::of(energy).cmp(&mood) {
            Ordering::Less => Mood::of(energy + SURE),
            Ordering::Equal => mood,
            Ordering::Greater => Mood::of(energy - SURE),
        };
        let on_a_bar = !self.music.steady || self.in_bar.rem_euclid(self.music.meter) < 0.2;
        if self.music.playing && sure != mood && on_a_bar {
            self.enter(sure);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLE: Style = Style::Toon;

    const DT: f64 = 1.0 / 60.0;

    /// Plays `seconds` of a song with a steady beat and says when each act began and on which
    /// place of the bar its first hit was.
    fn dance(dancer: &mut Dancer, song: Music, seconds: f64) -> Vec<(Act, f64)> {
        let mut acts = Vec::new();
        let mut began = f64::NEG_INFINITY;
        for i in 0..(seconds / DT) as usize {
            let clock = song.clock + i as f64 * DT * song.tempo / 60.0;
            dancer.hear(
                &Music {
                    clock,
                    in_bar: clock.rem_euclid(song.meter),
                    next: song.next.map(|n| Next {
                        seconds: n.seconds - i as f64 * DT,
                        ..n
                    }),
                    ..song
                },
                0.0,
            );
            dancer.advance(DT);
            if let Some(p) = dancer.puppet.playing() {
                if p.began > began {
                    began = p.began;
                    acts.push((p.act, f64::NAN));
                }
                if let (Some(hit), Some(last)) = (p.act.hits().first(), acts.last_mut())
                    && last.1.is_nan()
                    && dancer.puppet.time() - p.began >= *hit
                {
                    last.1 = clock;
                }
            }
        }
        acts
    }

    fn song(energy: f32) -> Music {
        Music {
            playing: true,
            tempo: 124.0,
            energy,
            audible: 1.0,
            ..Music::default()
        }
    }

    #[test]
    fn hits_fall_on_the_first_beat_of_a_phrase() {
        for energy in [0.1, 0.5, 0.9] {
            let acts = dance(&mut Dancer::new(STYLE, 7), song(energy), 200.0);
            let hits: Vec<f64> = acts.iter().map(|a| a.1).filter(|c| c.is_finite()).collect();
            assert!(hits.len() > 1, "{acts:?}");
            for clock in hits {
                let off = (clock + 16.0).rem_euclid(32.0) - 16.0;
                assert!(off.abs() < 0.12, "{off} beats off in {acts:?}");
            }
        }
    }

    #[test]
    fn a_song_only_has_the_gestures_of_its_mood_in_turn() {
        for (energy, mood) in [(0.1, Mood::Soft), (0.5, Mood::Lively), (0.9, Mood::Wild)] {
            let acts = dance(&mut Dancer::new(STYLE, 1), song(energy), 330.0);
            assert!(acts.len() > 2, "{acts:?}");
            assert!(acts.iter().all(|act| mood.gestures().contains(&act.0)));
            assert!(acts.windows(2).all(|two| two[0].0 != two[1].0), "{acts:?}");
        }
    }

    #[test]
    fn nothing_but_dancing_is_done_to_music() {
        // What people do with a hand while they listen. Everything else is a scene of its own.
        const DANCING: [Act; 4] = [Act::DanceSnaps, Act::DanceHorns, Act::RideWave, Act::Stroll];
        for mood in [Mood::Soft, Mood::Lively, Mood::Wild] {
            assert!(mood.gestures().iter().all(|act| DANCING.contains(act)));
        }
    }

    /// When the hand did something else than to wave, second by second.
    fn gestures(dancer: &mut Dancer, music: impl Fn(f64) -> Music, seconds: usize) -> Vec<bool> {
        let mut seen = vec![false; seconds];
        for i in 0..seconds * 60 {
            dancer.hear(&music(i as f64 * DT), 0.0);
            dancer.advance(DT);
            seen[i / 60] |= !dancer.is_free();
        }
        seen
    }

    #[test]
    fn it_waves_and_gestures_are_rare() {
        let beats = |energy: f32| {
            move |t: f64| {
                let clock = t * 124.0 / 60.0;
                let in_bar = clock.rem_euclid(4.0);
                Music {
                    clock,
                    in_bar,
                    ..song(energy)
                }
            }
        };
        let unknown = |t: f64| Music {
            steady: false,
            song_time: t,
            ..song(0.5)
        };
        let seen = [
            gestures(&mut Dancer::new(STYLE, 5), beats(0.1), 300),
            gestures(&mut Dancer::new(STYLE, 5), beats(0.5), 300),
            gestures(&mut Dancer::new(STYLE, 5), beats(0.9), 300),
            gestures(&mut Dancer::new(STYLE, 5), unknown, 300),
        ];
        for seen in seen {
            let busy = seen.iter().filter(|on| **on).count();
            assert!(busy > 0 && busy * 100 < seen.len() * 15, "{busy}");
            // Between two of them, and before the first one, the hand has waved for a while.
            let mut waved = 0;
            for on in seen {
                assert!(!on || waved == 0 || waved > 55, "only waved for {waved}");
                waved = if on { 0 } else { waved + 1 };
            }
        }
    }

    #[test]
    fn another_song_begins_with_waving() {
        let unknown = |from: f64| {
            move |t: f64| Music {
                steady: false,
                song_time: from + t,
                ..song(0.5)
            }
        };
        // It goes on in another place of the same song, or from the beginning of another one.
        for (from, gesture) in [(120.0, true), (0.0, false)] {
            let mut dancer = Dancer::new(STYLE, 4);
            gestures(&mut dancer, unknown(0.0), 50);
            let seen = gestures(&mut dancer, unknown(from), 40);
            assert_eq!(seen.contains(&true), gesture);
        }
    }

    #[test]
    fn the_horns_are_out_when_a_climax_begins() {
        // The hand has not waved for as long as it does before other gestures.
        let calm = Music {
            next: Some(Next {
                energy: 0.9,
                seconds: 44.0,
            }),
            ..song(0.4)
        };
        let acts = dance(&mut Dancer::new(STYLE, 1), calm, 45.0);
        let [(Act::DanceHorns, hit)] = acts[..] else {
            panic!("{acts:?}");
        };
        assert!((hit - 44.0 * 124.0 / 60.0).abs() < 0.6, "{hit}");
        // A section that is not wild has to wait.
        let next = calm.next.map(|next| Next {
            energy: 0.6,
            ..next
        });
        let acts = dance(&mut Dancer::new(STYLE, 1), Music { next, ..calm }, 45.0);
        assert!(acts.is_empty(), "{acts:?}");
    }

    #[test]
    fn what_was_asked_for_waits_for_what_was_asked_before() {
        // The slower the song, the longer a stroll takes.
        let slow = Music {
            tempo: 70.0,
            ..song(0.5)
        };
        let mut dancer = Dancer::new(STYLE, 5);
        dance(&mut dancer, slow, 3.0);
        dancer.play(Act::Stroll);
        let stroll = *dancer.puppet.playing().unwrap();
        dance(&mut dancer, slow, 1.0);
        dancer.play(Act::Vogue);
        dancer.play(Act::Vogue);
        // The first one goes on as if nothing had happened.
        assert_eq!(dancer.puppet.playing().unwrap().began, stroll.began);
        // After them the hand does nothing by itself for as long as after a gesture of its own.
        let acts = dance(&mut dancer, slow, 85.0);
        assert_eq!(
            acts.iter().map(|act| act.0).collect::<Vec<_>>(),
            [Act::Stroll, Act::Vogue, Act::Vogue]
        );
        // They are forgotten when the hand is told to be calm.
        dancer.play(Act::Stroll);
        dancer.play(Act::Vogue);
        dancer.calm();
        assert_eq!(dance(&mut dancer, slow, 5.0).len(), 0);
        // What the hand does by itself does not keep anybody waiting.
        dancer.start(Act::RideWave);
        dance(&mut dancer, slow, 1.0);
        dancer.play(Act::Vogue);
        assert_eq!(dancer.puppet.playing().unwrap().act, Act::Vogue);
    }

    #[test]
    fn stops_with_the_music_and_naps_after_a_long_silence() {
        let mut dancer = Dancer::new(STYLE, 5);
        dance(&mut dancer, song(0.9), 20.0);
        for _ in 0..(3.0 / DT) as usize {
            dancer.advance(DT);
        }
        assert!(dancer.is_free() && !dancer.naps());
        for _ in 0..((TIRED_AFTER + 20.0) / DT) as usize {
            dancer.advance(DT);
        }
        assert!(dancer.naps());
        dance(&mut dancer, song(0.5), 0.1);
        assert!(!dancer.naps());
    }
}
