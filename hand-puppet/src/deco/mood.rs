//! What the eyes on a finger feel like and where they look.

use super::plots::{Beat, Scene, scene};
use crate::acts::{Act, Throw};
use crate::puppet::Playing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Calm,
    Soft,
    Happy,
    Joy,
    Rest,
    Love,
    Tight,
    Wink,
    Wide,
    Shock,
    Spark,
    Plead,
    Angry,
    Fierce,
    Stern,
    Smug,
    Sly,
    Bored,
    Doubt,
    Sad,
    Focus,
    /// One eye is shut to take aim.
    Aim,
}

/// Where eyes look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Out of the picture.
    You,
    Up,
    Down,
    /// Away from the other hand and to it.
    Out,
    In,
    /// Where the finger points, or that of the other hand.
    Ahead,
    OtherAhead,
    /// At the thumb of the same hand.
    Thumb,
    /// At the other hand.
    Other,
    /// At what the acting hand writes with.
    Pen,
}

/// How an eye is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    Open,
    /// An arch, a closed lid, a heart and two lines that meet.
    Joy,
    Rest,
    Heart,
    Tight,
    /// One eye is open and the other an arch.
    Wink,
}

/// What a mood does with the eyes.
#[derive(Clone, Copy, Debug)]
pub struct Features {
    /// How far the upper lid of each eye is open, and how far the lower one is up.
    pub open: [f32; 2],
    pub lower: f32,
    /// How the lids slant: up at the outer end is stern, and less than 0 is sad.
    pub slant: f32,
    /// How large the pupils and the eyes are.
    pub pupil: f32,
    pub size: f32,
    pub drawn: Drawn,
    pub shines: bool,
    pub shakes: bool,
}

const PLAIN: Features = Features {
    open: [1.0; 2],
    lower: 0.0,
    slant: 0.0,
    pupil: 1.0,
    size: 1.0,
    drawn: Drawn::Open,
    shines: false,
    shakes: false,
};

const fn lids(open: f32, lower: f32, slant: f32, pupil: f32) -> Features {
    Features {
        open: [open; 2],
        lower,
        slant,
        pupil,
        ..PLAIN
    }
}

const fn drawn(drawn: Drawn) -> Features {
    Features { drawn, ..PLAIN }
}

impl Mood {
    pub const fn features(self) -> Features {
        match self {
            Self::Calm => PLAIN,
            Self::Soft => lids(0.86, 0.10, 0.0, 1.0),
            Self::Happy => lids(1.0, 0.40, 0.0, 1.10),
            Self::Joy => drawn(Drawn::Joy),
            Self::Rest => drawn(Drawn::Rest),
            Self::Love => Features {
                size: 1.06,
                ..drawn(Drawn::Heart)
            },
            Self::Tight => drawn(Drawn::Tight),
            Self::Wink => Features {
                lower: 0.30,
                pupil: 1.08,
                ..drawn(Drawn::Wink)
            },
            Self::Wide => Features {
                size: 1.13,
                pupil: 0.66,
                ..PLAIN
            },
            Self::Shock => Features {
                size: 1.20,
                pupil: 0.44,
                shakes: true,
                ..PLAIN
            },
            Self::Spark => Features {
                size: 1.08,
                pupil: 1.42,
                shines: true,
                ..PLAIN
            },
            Self::Plead => Features {
                size: 1.05,
                shines: true,
                ..lids(0.96, 0.0, -0.26, 1.45)
            },
            Self::Angry => lids(0.66, 0.0, 0.42, 0.88),
            Self::Fierce => lids(0.60, 0.22, 0.50, 0.74),
            Self::Stern => lids(0.66, 0.0, 0.20, 0.95),
            Self::Smug => lids(0.56, 0.26, 0.10, 1.0),
            Self::Sly => lids(0.54, 0.30, 0.34, 0.90),
            Self::Bored => lids(0.50, 0.0, 0.0, 0.95),
            Self::Doubt => Features {
                open: [0.46, 0.96],
                ..lids(1.0, 0.12, 0.0, 0.92)
            },
            Self::Sad => lids(0.74, 0.0, -0.40, 1.14),
            Self::Focus => lids(0.76, 0.24, 0.08, 0.95),
            Self::Aim => Features {
                drawn: Drawn::Wink,
                ..lids(0.80, 0.30, 0.0, 0.85)
            },
        }
    }

    /// The eyes of a fish are half shut as long as nothing happens.
    pub const fn on_a_fish(self) -> Features {
        const SLEEPY: f32 = 0.58;
        let mut out = self.features();
        if matches!(self, Self::Calm | Self::Happy) {
            out.open = [SLEEPY; 2];
        }
        out
    }

    /// How much the eyes bulge for a moment when the mood begins.
    pub const fn jolt(self) -> f32 {
        match self {
            Self::Wide | Self::Shock | Self::Spark | Self::Love => 3.2,
            _ => 1.2,
        }
    }
}

/// What a hand does when no act is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pastime {
    /// Its own finger taps, or one of the other hand.
    Taps,
    WatchesTaps,
    /// It moves with the music.
    Grooves,
    Waits,
}

/// What the mood of a hand depends on.
#[derive(Clone, Copy, Debug)]
pub struct Moment<'a> {
    /// The time and when the last act was over, in seconds.
    pub now: f64,
    pub idle_since: f64,
    pub playing: Option<&'a Playing>,
    pub actor: usize,
    pub thrown: [Throw; 2],
    pub pastime: [Pastime; 2],
}

fn latest(beats: &[Beat], t: f32) -> (Mood, Look) {
    let before = beats.iter().rev().find(|b| b.0 <= t);
    before
        .or(beats.first())
        .map_or((Mood::Calm, Look::You), |b| (b.1, b.2))
}

/// A number from 0 to 1 that is always the same for `n`.
fn chance(n: f64) -> f64 {
    let v = (n * 71.3).sin() * 43_758.545_3;
    v - v.floor()
}

impl Moment<'_> {
    /// The mood of hand `h` and where it looks.
    pub fn mood(&self, h: usize) -> (Mood, Look) {
        /// The throws of rock, paper, scissors are seen from here on.
        const THROWN: f32 = 1.75;
        let Some(playing) = self.playing else {
            return self.idle(h);
        };
        let t = (self.now - playing.began) as f32;
        if playing.act == Act::RockPaperScissors && t > THROWN {
            let (own, other) = (self.thrown[h], self.thrown[h ^ 1]);
            return if own.beats(other) {
                (Mood::Joy, Look::You)
            } else if other.beats(own) {
                (Mood::Sad, Look::Down)
            } else {
                (Mood::Doubt, Look::In)
            };
        }
        match scene(playing.act) {
            Scene::Same(beats) => latest(beats, t),
            Scene::Roles(acts, watches) => latest(if h == self.actor { acts } else { watches }, t),
            Scene::Sides(left, right) => latest([left, right][h], t),
            Scene::Idle => self.idle(h),
        }
    }

    /// It looks out of the picture mostly, and now and then at the other hand or somewhere else.
    /// After a while the lids get heavy.
    fn idle(&self, h: usize) -> (Mood, Look) {
        const LONG: f64 = 14.0;
        let side = h as f64;
        let r = chance((self.now / 2.3 + side * 0.37).floor() + side * 17.0);
        match self.pastime[h] {
            Pastime::Taps => (Mood::Focus, Look::Thumb),
            Pastime::WatchesTaps => (Mood::Calm, Look::Other),
            Pastime::Grooves => match r {
                r if r < 0.35 => (Mood::Joy, Look::You),
                r if r < 0.45 => (Mood::Rest, Look::You),
                r if r < 0.60 => (Mood::Happy, Look::Up),
                _ => (Mood::Happy, Look::You),
            },
            Pastime::Waits if self.now - self.idle_since > LONG => match r {
                r if r < 0.25 => (Mood::Bored, Look::Other),
                r if r < 0.40 => (Mood::Rest, Look::You),
                r if r < 0.60 => (Mood::Bored, Look::Down),
                _ => (Mood::Bored, Look::You),
            },
            Pastime::Waits => match r {
                r if r < 0.18 => (Mood::Calm, Look::Other),
                r if r < 0.28 => (Mood::Calm, Look::Up),
                r if r < 0.38 => (Mood::Calm, Look::Out),
                r if r < 0.46 => (Mood::Happy, Look::You),
                _ => (Mood::Calm, Look::You),
            },
        }
    }
}
