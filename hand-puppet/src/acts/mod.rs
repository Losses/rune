//! Everything the hands can do.

mod accents;
pub mod book;
pub(crate) mod dance;
mod fingers;
mod necklace;
mod pairs;
mod signs;
mod tricks;

use crate::puppet::Puppet;
use crate::style::Style;
pub use accents::{Accent, accents};
pub use pairs::Throw;

/// What there is to know about an act before it is played.
#[derive(Clone, Copy, Debug)]
struct Entry {
    perform: fn(&mut Puppet) -> f64,
    /// How much more room it takes at each side and above in a dress glove, in millimetres.
    dress_room: [f32; 2],
    /// The same in a toon glove.
    toon_room: [f32; 2],
    /// It takes both hands. In all others the second hand is out of the way.
    both: bool,
    /// When it has something to say to a beat, in seconds from its beginning.
    hits: &'static [f64],
}

const fn act(perform: fn(&mut Puppet) -> f64) -> Entry {
    Entry {
        perform,
        dress_room: [0.0, 0.0],
        toon_room: [0.0, 0.0],
        both: false,
        hits: &[],
    }
}

const fn duet(perform: fn(&mut Puppet) -> f64) -> Entry {
    Entry {
        both: true,
        ..act(perform)
    }
}

impl Entry {
    const fn room(mut self, dress: [f32; 2], toon: [f32; 2]) -> Self {
        self.dress_room = dress;
        self.toon_room = toon;
        self
    }

    const fn hits(mut self, hits: &'static [f64]) -> Self {
        self.hits = hits;
        self
    }
}

/// Makes the list of the acts: the name of each and its entry.
macro_rules! acts {
    ($($act:ident $name:literal $entry:expr,)*) => {
        /// An act of the hands.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Act {
            $($act,)*
            /// Holds a pose of the book. There are [`book::POSES`] of them.
            Book(u8),
        }

        impl Act {
            /// Every act but the poses of the book.
            pub const GESTURES: &'static [Self] = &[$(Self::$act,)*];

            fn entry(self) -> Option<&'static Entry> {
                match self {
                    $(Self::$act => {
                        const ENTRY: Entry = $entry;
                        Some(&ENTRY)
                    })*
                    Self::Book(_) => None,
                }
            }

            /// Its name in settings and in tests.
            pub fn name(self) -> String {
                match self {
                    $(Self::$act => String::from($name),)*
                    Self::Book(i) => format!("pose_{i}"),
                }
            }
        }
    };
}

acts! {
    Snap "snap" act(fingers::snap).hits(&[fingers::SNAP_HITS]),
    SnapAndShoot "snap_and_shoot" act(fingers::snap_and_shoot).hits(&[fingers::SHOT_HITS]),
    Flick "flick" act(fingers::flick).hits(&[fingers::FLICK_HITS]),
    Pinch "pinch" act(fingers::pinch),
    Take "take" act(fingers::take),
    Grab "grab" act(fingers::grab),
    Count "count" act(fingers::count).hits(&fingers::COUNTS),
    Ripple "ripple" act(fingers::ripple),
    Grip "grip" act(fingers::grip),
    TurnOver "turn_over" act(fingers::turn_over),
    Claw "claw" act(fingers::claw),
    Shrug "shrug" act(fingers::shrug),
    Beckon "beckon" act(signs::beckon),
    PointAtYou "point_at_you" act(signs::point_at_you),
    ThumbUp "thumb_up" act(signs::thumb_up),
    Okay "okay" act(signs::ok),
    Bye "bye" act(signs::bye).room([26.0, 0.0], [18.0, 0.0]),
    Wag "wag" act(signs::wag),
    Peace "peace" act(signs::peace),
    Rock "rock" act(signs::rock).hits(&signs::HORNS_THROWN),
    Phone "phone" act(signs::phone),
    Luck "luck" act(signs::luck),
    Bit "bit" act(signs::bit),
    Halt "halt" act(signs::halt),
    Please "please" act(signs::please),
    Punch "punch" act(signs::punch).hits(&[signs::PUNCH_HITS]),
    Knock "knock" act(signs::knock).hits(&signs::KNOCKS),
    Hitch "hitch" act(signs::hitch).room([9.0, 0.0], [0.0, 0.0]),
    PointAside "point_aside" act(signs::point_aside).room([4.0, 0.0], [4.0, 0.0]),
    Shoo "shoo" act(signs::shoo).room([0.0, 0.0], [4.0, 0.0]),
    Pump "pump" act(signs::pump).hits(&signs::PUMPS),
    Idea "idea" act(signs::idea),
    Ell "ell" act(signs::ell).room([6.0, 0.0], [0.0, 0.0]),
    SmallHeart "small_heart" act(signs::small_heart).room([0.0, 6.0], [0.0, 27.0]),
    MiddleFinger "middle_finger" act(signs::middle_finger).room([0.0, 0.0], [18.0, 0.0]),
    ThumbDown "thumb_down" act(signs::thumb_down),
    Come "come" act(signs::come),
    PointDown "point_down" act(signs::point_down),
    SoSo "so_so" act(signs::so_so).room([10.0, 0.0], [8.0, 0.0]),
    Chop "chop" act(signs::chop).room([0.0, 0.0], [0.0, 8.0]).hits(&signs::CHOPS),
    Salute "salute" act(signs::salute),
    Ciao "ciao" act(signs::ciao).room([0.0, 0.0], [7.0, 6.0]),
    Vulcan "vulcan" act(signs::vulcan),
    MicDrop "mic_drop" act(signs::mic_drop).hits(&[signs::DROPS]),
    LuckyCat "lucky_cat" act(signs::lucky_cat),
    Pat "pat" act(signs::pat).room([0.0, 0.0], [16.0, 0.0]),
    Walk "walk" act(signs::walk),
    Salt "salt" act(tricks::salt).room([23.0, 11.0], [17.0, 7.0]),
    PullCord "pull_cord" act(tricks::pull_cord),
    FlipSwitch "flip_switch" act(tricks::flip_switch).room([27.0, 0.0], [23.0, 0.0]),
    MimeSwitch "mime_switch" act(tricks::mime_switch).room([27.0, 0.0], [0.0, 0.0]),
    PressButton "press_button" act(tricks::press_button).room([11.0, 0.0], [21.0, 0.0]).hits(&tricks::PRESSES),
    MimeButton "mime_button" act(tricks::mime_button).hits(&tricks::PRESSES),
    Write "write" act(tricks::write).room([28.0, 0.0], [13.0, 0.0]),
    SpinPencil "spin_pencil" act(tricks::spin_pencil).room([0.0, 0.0], [5.0, 0.0]),
    WaveWand "wave_wand" act(tricks::wave_wand).room([0.0, 0.0], [8.0, 0.0]).hits(&tricks::WAND_TAPS),
    ShowCard "show_card" act(tricks::show_card).room([0.0, 0.0], [10.0, 0.0]),
    GiveFlower "give_flower" act(tricks::give_flower).room([0.0, 0.0], [16.0, 24.0]),
    DrinkTea "drink_tea" act(tricks::drink_tea).room([16.0, 0.0], [30.0, 0.0]),
    Paint "paint" act(tricks::paint).room([30.0, 0.0], [37.0, 0.0]),
    HoldCigar "hold_cigar" act(tricks::hold_cigar).room([4.0, 15.0], [19.0, 30.0]).hits(&tricks::ASH_FALLS),
    EatCarrot "eat_carrot" act(tricks::eat_carrot).room([26.0, 0.0], [35.0, 0.0]).hits(&tricks::BITES),
    CarryVase "carry_vase" act(tricks::carry_vase).room([17.0, 0.0], [29.0, 40.0]),
    Twirl "twirl" act(necklace::twirl).room([7.0, 0.0], [23.0, 16.0]).hits(&necklace::TWIRLS),
    DanceSnaps "dance_snaps" act(dance::snaps).hits(&dance::ON_BEAT),
    DanceHorns "dance_horns" act(dance::horns).hits(&dance::ON_BEAT),
    Countdown "countdown" act(dance::countdown).hits(&dance::ON_BEAT),
    Stroll "stroll" act(dance::stroll).hits(&dance::WALKS),
    Vogue "vogue" act(dance::vogue).hits(&dance::ON_BEAT),
    Drum "drum" act(dance::drum).hits(&dance::ON_BEAT),
    Conduct "conduct" act(dance::conduct).hits(&dance::ON_BEAT),
    JazzHand "jazz_hand" act(dance::jazz).hits(&dance::ON_BEAT),
    RideWave "ride_wave" act(dance::ride).hits(&dance::ON_BEAT),
    PluckPetals "pluck_petals" duet(tricks::pluck_petals).room([102.0, 68.0], [30.0, 84.0]),
    Swipe "swipe" duet(necklace::swipe).room([46.0, 21.0], [27.0, 31.0]).hits(&[necklace::TEARS]),
    Steeple "steeple" duet(pairs::steeple),
    Heart "heart" duet(pairs::heart).hits(&pairs::HEARTBEATS),
    Pray "pray" duet(pairs::pray),
    Clap "clap" duet(pairs::clap).hits(&pairs::CLAPS),
    Applaud "applaud" duet(pairs::applaud),
    Cup "cup" duet(pairs::cup),
    Frame "frame" duet(pairs::frame).room([0.0, 0.0], [0.0, 4.0]),
    Triangle "triangle" duet(pairs::triangle).room([7.0, 0.0], [0.0, 0.0]),
    RubHands "rub_hands" duet(pairs::rub_hands),
    WrapFist "wrap_fist" duet(pairs::wrap_fist),
    Bump "bump" duet(pairs::bump).room([12.0, 0.0], [14.0, 3.0]).hits(&[pairs::BUMPS]),
    Shout "shout" duet(pairs::shout),
    Cover "cover" duet(pairs::cover).room([13.0, 0.0], [11.0, 0.0]),
    Guns "guns" duet(pairs::guns).room([27.0, 0.0], [22.0, 0.0]).hits(&pairs::SHOTS[0]),
    RockPaperScissors "rock_paper_scissors" duet(throw).room([22.0, 0.0], [14.0, 0.0]),
    PinkyPromise "pinky_promise" duet(pairs::pinky_promise),
    ShakeHands "shake_hands" duet(pairs::shake_hands),
    Talk "talk" duet(pairs::talk).room([12.0, 0.0], [0.0, 0.0]),
    Tug "tug" duet(pairs::tug).room([6.0, 10.0], [0.0, 13.0]),
    Lace "lace" duet(pairs::lace),
    Poke "poke" duet(pairs::poke).room([32.0, 0.0], [0.0, 0.0]),
    Seize "seize" duet(pairs::seize).hits(&[pairs::SEIZES]),
    Tickle "tickle" duet(pairs::tickle),
    Startle "startle" duet(pairs::startle).room([80.0, 5.0], [29.0, 3.0]).hits(&[pairs::JUMPS]),
}

/// How far two palms that are pressed together give way, in metres.
fn palms_give(style: Style) -> f32 {
    style.pick(0.0085, 0.0165)
}

/// Rock, paper, scissors with other throws each time.
fn throw(p: &mut Puppet) -> f64 {
    let all = Throw::ALL;
    // Every fourth of the nine rounds that there are, so that both hands change.
    let round = p.rounds * 4 % (all.len() * all.len());
    p.rounds += 1;
    pairs::rock_paper_scissors(p, [all[round / all.len()], all[round % all.len()]])
}

impl Act {
    /// Begins the act and says how long it takes in seconds.
    pub(crate) fn perform(self, p: &mut Puppet) -> f64 {
        match (self, self.entry()) {
            (Self::Book(i), _) => book::hold(p, usize::from(i)),
            (_, Some(entry)) => (entry.perform)(p),
            (_, None) => 0.0,
        }
    }

    /// Whether it is a step of a dance: it goes with the beat from its beginning to its end.
    pub fn is_step(self) -> bool {
        matches!(
            self,
            Self::DanceSnaps
                | Self::DanceHorns
                | Self::Countdown
                | Self::Stroll
                | Self::Vogue
                | Self::Drum
                | Self::Conduct
                | Self::JazzHand
                | Self::RideWave
        )
    }

    /// How much more room the act takes at each side and above, in millimetres.
    pub fn room(self, style: Style) -> [f32; 2] {
        match self.entry() {
            Some(entry) => style.pick(entry.dress_room, entry.toon_room),
            None => [style.pick(48.0, 22.0), 0.0],
        }
    }

    /// How far a hand that is alone reaches past the picture on its inner side with what it holds
    /// or throws, in millimetres.
    pub(crate) fn leans_over(self) -> f32 {
        match self {
            Self::EatCarrot => 62.0,
            Self::WaveWand => 26.0,
            Self::Twirl | Self::HoldCigar => 14.0,
            Self::PressButton => 10.0,
            _ => 0.0,
        }
    }

    /// Whether the second hand has something to do too.
    pub fn takes_both(self) -> bool {
        match self {
            Self::Book(i) => book::takes_both(usize::from(i)),
            _ => self.entry().is_some_and(|e| e.both),
        }
    }

    /// Whether the hand is at something then that stays where it is, so that it cannot move freely.
    pub fn is_held(self) -> bool {
        matches!(
            self,
            Self::PullCord
                | Self::FlipSwitch
                | Self::PressButton
                | Self::Salt
                | Self::Drum
                | Self::Knock
        )
    }

    /// When the act snaps, knocks, claps or throws, in seconds from its beginning.
    pub fn hits(self) -> &'static [f64] {
        self.entry().map_or(&[], |e| e.hits)
    }

    /// The number that stands for this act outside of the crate.
    pub fn number(self) -> u32 {
        match self {
            Self::Book(i) => BOOK + u32::from(i),
            _ => Self::GESTURES.iter().position(|&a| a == self).unwrap_or(0) as u32,
        }
    }

    pub fn from_number(number: u32) -> Option<Self> {
        match number.checked_sub(BOOK) {
            Some(i) if (i as usize) < book::POSES => Some(Self::Book(i as u8)),
            Some(_) => None,
            None => Self::GESTURES.get(number as usize).copied(),
        }
    }
}

/// The number of the first pose of the book.
const BOOK: u32 = 1000;
