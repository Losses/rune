//! What the eyes on a finger show and look at during every act.

use super::mood::Look::{self, Ahead, Down, In, Other, OtherAhead, Out, Pen, Thumb, Up, You};
use super::mood::Mood::{self, *};
use crate::acts::Act;

/// From this second on a mood, and where the eyes look.
pub type Beat = (f32, Mood, Look);

/// Who has which part in an act.
#[derive(Clone, Copy, Debug)]
pub enum Scene {
    /// Both hands have the same one.
    Same(&'static [Beat]),
    /// The hand that acts, and the one that watches.
    Roles(&'static [Beat], &'static [Beat]),
    /// The left hand and the right one.
    Sides(&'static [Beat], &'static [Beat]),
    /// Nobody has one.
    Idle,
}

/// The parts of an act.
#[expect(clippy::approx_constant, reason = "6.28 is a time in seconds")]
pub fn scene(act: Act) -> Scene {
    match act {
        Act::Snap => Scene::Roles(
            &[(0.0, Focus, Thumb), (0.92, Smug, You)],
            &[
                (0.0, Calm, Other),
                (0.92, Shock, Other),
                (1.35, Spark, Other),
            ],
        ),
        Act::SnapAndShoot => Scene::Roles(
            &[(0.0, Focus, Thumb), (0.8, Aim, Ahead), (1.7, Smug, You)],
            &[(0.0, Calm, Other), (0.88, Shock, Other), (1.7, Wide, Other)],
        ),
        Act::Flick => Scene::Roles(
            &[(0.0, Focus, Thumb), (0.98, Smug, You)],
            &[
                (0.0, Calm, Other),
                (0.98, Tight, Other),
                (1.45, Doubt, Other),
            ],
        ),
        Act::Pinch => Scene::Roles(
            &[(0.0, Focus, Down), (1.2, Focus, Thumb), (2.2, Soft, You)],
            &[(0.0, Calm, Other)],
        ),
        Act::Take => Scene::Roles(
            &[(0.0, Focus, Down), (1.5, Happy, Thumb), (2.8, Soft, You)],
            &[(0.0, Calm, Other), (1.4, Wide, Other)],
        ),
        Act::Grab => Scene::Roles(
            &[(0.0, Wide, Up), (0.72, Fierce, Thumb), (1.4, Happy, You)],
            &[(0.0, Calm, Other), (0.8, Wide, Other)],
        ),
        Act::Count => Scene::Roles(
            &[(0.0, Soft, Up), (0.5, Focus, Thumb), (2.8, Smug, You)],
            &[(0.0, Calm, Other), (1.8, Doubt, Other), (2.8, Happy, Other)],
        ),
        Act::Ripple => Scene::Same(&[(0.0, Happy, Thumb), (2.6, Joy, You)]),
        Act::Grip => Scene::Same(&[
            (0.0, Focus, Thumb),
            (0.4, Tight, You),
            (0.9, Soft, Thumb),
            (1.3, Tight, You),
            (1.8, Calm, You),
        ]),
        Act::TurnOver => Scene::Same(&[(0.0, Calm, You), (0.5, Soft, Thumb), (1.5, Calm, You)]),
        Act::Claw => Scene::Same(&[(0.0, Sly, You), (0.4, Fierce, You), (2.0, Joy, You)]),
        Act::Shrug => Scene::Same(&[(0.0, Soft, You), (0.4, Doubt, Up), (1.1, Bored, You)]),
        Act::Beckon => Scene::Roles(
            &[(0.0, Smug, You)],
            &[(0.0, Calm, Other), (1.2, Doubt, You)],
        ),
        Act::PointAtYou => Scene::Roles(
            &[(0.0, Stern, You), (0.4, Fierce, You), (2.0, Smug, You)],
            &[(0.0, Calm, Other), (0.7, Doubt, You)],
        ),
        Act::ThumbUp => Scene::Roles(
            &[(0.0, Happy, You), (0.4, Wink, You), (1.6, Joy, You)],
            &[(0.0, Calm, Other), (0.6, Happy, Other), (1.2, Joy, You)],
        ),
        Act::Okay => Scene::Roles(
            &[(0.0, Happy, You), (0.5, Wink, You), (1.8, Happy, You)],
            &[(0.0, Calm, Other), (0.7, Happy, You)],
        ),
        Act::Bye => Scene::Roles(
            &[(0.0, Happy, You), (0.5, Joy, You), (2.2, Happy, You)],
            &[(0.0, Calm, You), (0.9, Sad, You)],
        ),
        Act::Wag => Scene::Roles(
            &[(0.0, Stern, You), (0.4, Angry, You), (2.4, Bored, You)],
            &[(0.0, Calm, Other), (0.8, Sad, Other), (1.8, Sad, Down)],
        ),
        Act::Peace => Scene::Roles(
            &[
                (0.0, Happy, You),
                (0.4, Joy, You),
                (1.5, Wink, You),
                (2.4, Happy, You),
            ],
            &[(0.0, Calm, Other), (0.6, Joy, You)],
        ),
        Act::Rock => Scene::Roles(
            &[(0.0, Fierce, You), (0.5, Tight, You), (2.4, Joy, You)],
            &[(0.0, Calm, Other), (0.7, Joy, You)],
        ),
        Act::Phone => Scene::Roles(
            &[
                (0.0, Soft, In),
                (0.5, Happy, Out),
                (1.3, Joy, Out),
                (2.1, Happy, You),
            ],
            &[(0.0, Calm, Other), (1.0, Doubt, Other)],
        ),
        Act::Luck => Scene::Roles(
            &[(0.0, Plead, Up), (0.5, Rest, You), (2.5, Plead, You)],
            &[(0.0, Calm, Other), (0.8, Plead, Up)],
        ),
        Act::Bit => Scene::Roles(
            &[(0.0, Focus, Thumb), (1.8, Plead, You)],
            &[(0.0, Calm, Other), (0.8, Focus, Other), (1.6, Doubt, You)],
        ),
        Act::Halt => Scene::Roles(
            &[(0.0, Stern, You), (0.35, Angry, You), (2.1, Stern, You)],
            &[(0.0, Calm, Other), (0.4, Shock, Other), (1.2, Wide, You)],
        ),
        Act::Please => Scene::Roles(
            &[
                (0.0, Happy, You),
                (0.5, Joy, You),
                (1.4, Happy, Ahead),
                (2.2, Happy, You),
            ],
            &[(0.0, Calm, You), (0.6, Happy, OtherAhead)],
        ),
        Act::Punch => Scene::Roles(
            &[
                (0.0, Fierce, You),
                (0.6, Tight, You),
                (0.8, Fierce, You),
                (1.6, Smug, You),
            ],
            &[(0.0, Calm, Other), (0.36, Shock, Other), (1.5, Wide, Other)],
        ),
        Act::Knock => Scene::Roles(
            &[(0.0, Soft, Ahead), (0.5, Focus, Ahead), (1.6, Soft, You)],
            &[(0.0, Calm, Other), (1.2, Wide, In), (1.8, Doubt, You)],
        ),
        Act::Hitch => Scene::Roles(
            &[
                (0.0, Plead, You),
                (0.6, Plead, Out),
                (1.5, Plead, You),
                (2.4, Sad, Down),
            ],
            &[(0.0, Calm, Out), (1.2, Bored, Out), (2.3, Sad, Other)],
        ),
        Act::PointAside => Scene::Roles(
            &[
                (0.0, Soft, Ahead),
                (0.5, Focus, Ahead),
                (1.7, Soft, You),
                (1.95, Focus, Ahead),
            ],
            &[(0.0, Calm, Other), (0.7, Wide, Out)],
        ),
        Act::Shoo => Scene::Roles(
            &[(0.0, Bored, You), (0.4, Angry, You), (1.7, Bored, Out)],
            &[(0.0, Calm, Other), (0.7, Sad, Down)],
        ),
        Act::Pump => Scene::Roles(
            &[
                (0.0, Focus, You),
                (0.4, Fierce, You),
                (0.95, Joy, You),
                (2.2, Happy, You),
            ],
            &[(0.0, Calm, Other), (0.8, Spark, Other)],
        ),
        Act::Idea => Scene::Roles(
            &[(0.0, Soft, Up), (0.46, Spark, You), (1.9, Happy, You)],
            &[(0.0, Calm, Up), (0.5, Wide, Other), (1.2, Spark, Other)],
        ),
        Act::Ell => Scene::Roles(
            &[(0.0, Smug, You), (0.5, Smug, Thumb), (1.4, Wink, You)],
            &[(0.0, Calm, Other), (0.8, Smug, You)],
        ),
        Act::SmallHeart => Scene::Roles(
            &[(0.0, Soft, Thumb), (0.6, Love, You), (2.6, Joy, You)],
            &[
                (0.0, Calm, Other),
                (0.7, Spark, Other),
                (1.2, Love, Other),
                (2.6, Happy, You),
            ],
        ),
        Act::MiddleFinger => Scene::Roles(
            &[(0.0, Bored, You), (0.35, Fierce, You), (1.9, Smug, You)],
            &[(0.0, Calm, Other), (0.4, Shock, Other), (1.0, Shock, You)],
        ),
        Act::ThumbDown => Scene::Roles(
            &[(0.0, Bored, You), (0.5, Angry, You), (2.2, Bored, Out)],
            &[(0.0, Calm, Other), (0.8, Sad, Other), (1.6, Sad, Down)],
        ),
        Act::Come => Scene::Roles(
            &[(0.0, Happy, You), (0.8, Joy, You), (2.2, Happy, You)],
            &[(0.0, Happy, You)],
        ),
        Act::PointDown => Scene::Roles(
            &[(0.0, Stern, You), (0.5, Stern, Down), (2.2, Stern, You)],
            &[(0.0, Calm, Other), (0.7, Focus, Down)],
        ),
        Act::SoSo => Scene::Roles(
            &[(0.0, Doubt, You), (0.7, Bored, You), (1.9, Doubt, You)],
            &[(0.0, Calm, Other), (1.0, Bored, You)],
        ),
        Act::Chop => Scene::Roles(
            &[(0.0, Stern, You), (0.3, Fierce, Down), (1.9, Smug, You)],
            &[
                (0.0, Calm, Other),
                (0.74, Tight, Other),
                (1.05, Wide, Other),
                (1.38, Tight, Other),
                (1.72, Shock, Other),
            ],
        ),
        Act::Salute => Scene::Roles(
            &[(0.0, Stern, You), (1.55, Soft, You)],
            &[(0.0, Stern, You), (1.55, Soft, You)],
        ),
        Act::Ciao => Scene::Roles(
            &[(0.0, Smug, You), (0.6, Wink, You), (1.7, Smug, You)],
            &[(0.0, Calm, Other), (0.8, Happy, Other)],
        ),
        Act::Vulcan => Scene::Roles(
            &[(0.0, Stern, You), (2.4, Soft, You)],
            &[(0.0, Calm, Other), (0.9, Doubt, Other)],
        ),
        Act::MicDrop => Scene::Roles(
            &[(0.0, Bored, You), (0.9, Soft, Down), (1.7, Bored, You)],
            &[(0.0, Calm, Other), (0.9, Wide, Down), (1.6, Shock, Down)],
        ),
        Act::LuckyCat => Scene::Roles(
            &[(0.0, Happy, You), (0.6, Joy, You), (3.0, Happy, You)],
            &[(0.0, Calm, Other), (1.2, Happy, Other)],
        ),
        Act::Pat => Scene::Roles(
            &[(0.0, Soft, Down), (0.6, Happy, Down), (2.8, Joy, You)],
            &[(0.0, Calm, Other), (0.8, Happy, You), (1.6, Joy, You)],
        ),
        Act::Walk => Scene::Roles(
            &[(0.0, Soft, Down), (0.6, Happy, Ahead), (2.9, Joy, You)],
            &[(0.0, Calm, Other), (1.2, Happy, Other)],
        ),
        Act::Salt => Scene::Roles(
            &[(0.0, Focus, Down), (4.4, Smug, You)],
            &[(0.0, Calm, Down), (1.0, Spark, Down)],
        ),
        Act::PullCord => Scene::Roles(
            &[
                (0.0, Plead, Up),
                (0.9, Focus, Up),
                (1.55, Tight, Up),
                (1.95, Spark, Up),
                (2.6, Happy, You),
            ],
            &[
                (0.0, Plead, You),
                (0.9, Plead, Up),
                (1.55, Tight, You),
                (1.95, Spark, Up),
                (2.8, Joy, You),
            ],
        ),
        Act::FlipSwitch => Scene::Roles(
            &[
                (0.0, Soft, Ahead),
                (0.6, Focus, Ahead),
                (1.25, Wide, You),
                (1.7, Focus, Ahead),
                (2.85, Spark, You),
                (3.4, Happy, You),
            ],
            &[
                (0.0, Calm, Other),
                (1.25, Shock, You),
                (2.0, Plead, Other),
                (2.85, Spark, Other),
                (3.4, Happy, You),
            ],
        ),
        Act::MimeSwitch => Scene::Roles(
            &[
                (0.0, Soft, Ahead),
                (0.6, Focus, Ahead),
                (1.3, Smug, You),
                (1.8, Focus, Ahead),
                (2.9, Joy, You),
            ],
            &[
                (0.0, Calm, Other),
                (1.2, Doubt, Other),
                (2.4, Doubt, You),
                (3.0, Bored, You),
            ],
        ),
        Act::PressButton => Scene::Roles(
            &[
                (0.0, Soft, Down),
                (0.6, Focus, Down),
                (1.2, Spark, Down),
                (1.7, Focus, Down),
                (2.3, Smug, You),
            ],
            &[
                (0.0, Calm, Other),
                (0.8, Focus, Down),
                (1.2, Spark, Down),
                (2.2, Wide, Down),
                (2.7, Happy, You),
            ],
        ),
        Act::MimeButton => Scene::Roles(
            &[
                (0.0, Soft, Down),
                (0.6, Focus, Down),
                (1.3, Happy, Down),
                (1.7, Focus, Down),
                (2.4, Smug, You),
            ],
            &[
                (0.0, Calm, Other),
                (1.2, Doubt, Down),
                (2.2, Doubt, Other),
                (2.8, Bored, You),
            ],
        ),
        Act::Write => Scene::Same(&[(0.0, Soft, Down), (0.5, Focus, Pen), (4.3, Happy, You)]),
        Act::SpinPencil => Scene::Roles(
            &[(0.0, Focus, Thumb), (0.7, Smug, Pen), (3.3, Smug, You)],
            &[(0.0, Calm, Other), (0.8, Wide, Pen), (2.4, Spark, Pen)],
        ),
        Act::WaveWand => Scene::Roles(
            &[(0.0, Sly, You), (0.9, Focus, Thumb), (2.2, Spark, You)],
            &[
                (0.0, Calm, Other),
                (1.2, Doubt, Other),
                (2.22, Shock, Other),
                (2.7, Spark, Other),
            ],
        ),
        Act::ShowCard => Scene::Roles(
            &[(0.0, Smug, You), (2.7, Wink, You)],
            &[
                (0.0, Calm, Other),
                (0.9, Wide, Other),
                (1.7, Doubt, Other),
                (2.7, Shock, Other),
            ],
        ),
        Act::GiveFlower => Scene::Roles(
            &[
                (0.0, Plead, You),
                (1.4, Happy, You),
                (3.0, Sad, Down),
                (4.2, Plead, You),
            ],
            &[
                (0.0, Calm, Other),
                (1.4, Spark, Other),
                (2.0, Love, Other),
                (3.1, Wide, Down),
                (3.8, Happy, Other),
            ],
        ),
        Act::DrinkTea => Scene::Roles(
            &[
                (0.0, Soft, In),
                (1.6, Happy, In),
                (1.95, Rest, You),
                (3.05, Joy, You),
                (3.8, Soft, You),
            ],
            &[(0.0, Calm, Other), (2.3, Happy, Other)],
        ),
        Act::Paint => Scene::Roles(
            &[(0.0, Soft, Down), (0.6, Focus, Pen), (3.4, Spark, You)],
            &[(0.0, Calm, Other), (1.0, Wide, Pen), (3.2, Spark, Other)],
        ),
        Act::HoldCigar => Scene::Roles(
            &[
                (0.0, Smug, You),
                (1.6, Rest, You),
                (2.7, Smug, Up),
                (4.4, Bored, You),
            ],
            &[
                (0.0, Calm, Other),
                (1.4, Doubt, Other),
                (2.9, Tight, Out),
                (3.6, Bored, Out),
            ],
        ),
        Act::EatCarrot => Scene::Roles(
            &[(0.0, Happy, You), (0.9, Joy, You), (2.6, Smug, You)],
            &[(0.0, Calm, Other), (0.8, Spark, Other), (2.0, Wide, Other)],
        ),
        Act::CarryVase => Scene::Roles(
            &[(0.0, Focus, Thumb), (1.0, Happy, In), (3.4, Joy, You)],
            &[(0.0, Calm, Other), (1.0, Spark, Other)],
        ),
        Act::Twirl => Scene::Roles(
            &[
                (0.0, Happy, Thumb),
                (1.1, Focus, Thumb),
                (1.9, Joy, You),
                (5.0, Smug, You),
            ],
            &[
                (0.0, Calm, Other),
                (1.2, Wide, Other),
                (2.2, Spark, Other),
                (4.6, Happy, Other),
            ],
        ),
        Act::PluckPetals => Scene::Sides(
            &[
                (0.0, Soft, You),
                (0.9, Spark, Thumb),
                (1.74, Wide, Other),
                (2.4, Soft, Thumb),
                (3.06, Wide, Thumb),
                (4.8, Sad, Thumb),
                (6.2, Sad, You),
            ],
            &[
                (0.0, Plead, In),
                (1.76, Love, In),
                (2.6, Focus, In),
                (3.08, Sad, In),
                (3.75, Plead, In),
                (4.3, Tight, In),
                (4.85, Love, You),
                (6.4, Joy, You),
            ],
        ),
        Act::Swipe => Scene::Roles(
            &[
                (0.0, Calm, Other),
                (0.95, Sly, Other),
                (1.36, Joy, Thumb),
                (1.98, Sly, You),
                (2.4, Sly, Other),
                (2.85, Focus, Thumb),
                (3.42, Tight, You),
                (3.8, Sly, Other),
                (4.26, Fierce, Thumb),
                (4.7, Joy, Thumb),
                (5.78, Wide, Other),
                (6.2, Smug, You),
                (7.0, Plead, You),
                (7.5, Smug, Other),
                (8.14, Plead, You),
                (8.7, Rest, You),
            ],
            &[
                (0.0, Happy, Down),
                (1.1, Smug, You),
                (1.9, Joy, You),
                (3.0, Rest, You),
                (3.5, Doubt, You),
                (3.9, Bored, You),
                (4.42, Wide, Down),
                (4.86, Doubt, Thumb),
                (5.72, Shock, Down),
                (6.28, Angry, Other),
                (7.0, Fierce, Other),
                (8.7, Sad, Down),
            ],
        ),
        Act::Steeple => Scene::Same(&[(0.0, Sly, In), (0.9, Sly, You), (2.6, Smug, You)]),
        Act::Heart => Scene::Same(&[(0.0, Happy, In), (0.85, Love, You), (2.6, Joy, You)]),
        Act::Pray => Scene::Same(&[(0.0, Soft, In), (0.55, Rest, You), (2.9, Soft, You)]),
        Act::Clap => Scene::Same(&[(0.0, Happy, In), (0.6, Joy, You), (3.0, Happy, You)]),
        Act::Applaud => Scene::Same(&[
            (0.0, Happy, In),
            (0.7, Joy, You),
            (2.2, Happy, In),
            (3.0, Joy, You),
        ]),
        Act::Cup => Scene::Same(&[(0.0, Soft, Up), (0.7, Spark, Up), (2.2, Plead, You)]),
        Act::Frame => Scene::Same(&[(0.0, Focus, You), (0.8, Aim, You), (2.6, Smug, You)]),
        Act::Triangle => Scene::Same(&[(0.0, Soft, In), (0.8, Focus, You), (2.4, Soft, You)]),
        Act::RubHands => Scene::Same(&[(0.0, Sly, In), (0.8, Sly, You), (1.9, Sly, In)]),
        Act::WrapFist => Scene::Same(&[
            (0.0, Stern, You),
            (0.9, Rest, You),
            (2.2, Stern, You),
            (3.0, Soft, You),
        ]),
        Act::Bump => Scene::Same(&[
            (0.0, Fierce, In),
            (0.66, Tight, In),
            (1.0, Joy, In),
            (2.0, Happy, You),
        ]),
        Act::Shout => Scene::Same(&[
            (0.0, Soft, You),
            (0.8, Focus, You),
            (0.96, Tight, You),
            (1.24, Focus, You),
            (1.5, Tight, You),
            (2.3, Happy, You),
        ]),
        Act::Cover => Scene::Same(&[
            (0.0, Wide, In),
            (0.5, Fierce, In),
            (1.4, Spark, In),
            (2.1, Sly, You),
            (2.9, Wide, In),
            (3.4, Doubt, You),
        ]),
        Act::Guns => Scene::Sides(
            &[
                (0.0, Smug, You),
                (0.6, Aim, Ahead),
                (1.4, Wink, You),
                (2.4, Smug, You),
            ],
            &[
                (0.0, Smug, You),
                (0.6, Smug, You),
                (1.4, Aim, Ahead),
                (2.4, Wink, You),
            ],
        ),
        Act::RockPaperScissors => Scene::Same(&[
            (0.0, Focus, In),
            (0.4, Stern, In),
            (1.26, Wide, In),
            (1.7, Doubt, In),
        ]),
        Act::PinkyPromise => Scene::Same(&[(0.0, Happy, In), (1.2, Joy, In), (3.4, Happy, You)]),
        Act::ShakeHands => Scene::Same(&[
            (0.0, Soft, In),
            (0.9, Happy, In),
            (2.2, Joy, You),
            (3.6, Happy, In),
        ]),
        Act::Talk => Scene::Sides(
            &[
                (0.0, Soft, In),
                (0.6, Angry, In),
                (1.3, Bored, In),
                (2.15, Fierce, In),
                (3.18, Angry, Out),
            ],
            &[
                (0.0, Soft, In),
                (0.6, Bored, In),
                (1.34, Angry, In),
                (2.1, Doubt, In),
                (2.26, Fierce, In),
                (3.18, Angry, Out),
            ],
        ),
        Act::Tug => Scene::Roles(
            &[
                (0.0, Bored, You),
                (0.55, Doubt, Other),
                (0.95, Angry, Other),
                (2.7, Smug, Other),
                (3.4, Bored, You),
            ],
            &[
                (0.0, Sly, You),
                (0.5, Plead, Up),
                (1.28, Shock, Other),
                (2.1, Sad, Other),
                (2.8, Sad, Down),
            ],
        ),
        Act::Lace => Scene::Same(&[(0.0, Focus, In), (0.9, Rest, You), (2.8, Happy, In)]),
        Act::Poke => Scene::Sides(
            &[
                (0.0, Plead, Down),
                (1.0, Plead, In),
                (2.0, Plead, Down),
                (3.4, Happy, In),
            ],
            &[
                (0.0, Plead, In),
                (1.2, Plead, Down),
                (2.4, Plead, In),
                (3.4, Happy, You),
            ],
        ),
        Act::Seize => Scene::Same(&[
            (0.0, Wide, Ahead),
            (0.98, Fierce, Thumb),
            (1.55, Smug, Down),
            (2.2, Wide, Down),
            (3.0, Doubt, You),
        ]),
        Act::Tickle => Scene::Same(&[
            (0.0, Sly, In),
            (1.2, Sly, You),
            (2.1, Wide, You),
            (2.4, Joy, You),
            (4.0, Happy, You),
        ]),
        Act::Startle => Scene::Sides(
            &[
                (0.0, Calm, You),
                (0.28, Shock, In),
                (1.9, Shock, You),
                (2.5, Plead, In),
                (3.2, Sad, You),
            ],
            &[
                (0.0, Calm, You),
                (0.28, Shock, In),
                (1.9, Shock, You),
                (2.5, Plead, In),
                (3.2, Sad, You),
            ],
        ),
        Act::DanceSnaps => Scene::Same(&[
            (0.0, Smug, You),
            (1.0, Wink, You),
            (2.0, Joy, You),
            (3.0, Smug, Thumb),
            (4.0, Joy, You),
        ]),
        Act::DanceHorns => Scene::Same(&[
            (0.0, Fierce, You),
            (0.5, Tight, You),
            (1.5, Fierce, Up),
            (2.5, Joy, You),
        ]),
        Act::Countdown => Scene::Same(&[
            (0.0, Focus, You),
            (0.5, Focus, Thumb),
            (1.5, Wide, You),
            (2.0, Spark, You),
        ]),
        Act::Stroll => Scene::Same(&[
            (0.0, Happy, Ahead),
            (1.2, Joy, You),
            (2.4, Happy, Ahead),
            (4.0, Joy, You),
        ]),
        Act::Vogue => Scene::Same(&[
            (0.0, Smug, You),
            (1.0, Rest, You),
            (2.0, Smug, Out),
            (3.0, Wink, You),
        ]),
        Act::Drum => Scene::Same(&[
            (0.0, Focus, Down),
            (1.0, Happy, You),
            (2.0, Focus, Down),
            (3.0, Joy, You),
        ]),
        Act::Conduct => Scene::Same(&[
            (0.0, Soft, Ahead),
            (1.0, Rest, You),
            (2.5, Soft, Up),
            (4.0, Rest, You),
        ]),
        Act::JazzHand => Scene::Same(&[(0.0, Spark, You), (1.2, Joy, You)]),
        Act::RideWave => Scene::Same(&[(0.0, Happy, Ahead), (1.5, Rest, You), (3.0, Soft, Ahead)]),
        Act::Book(_) => Scene::Idle,
    }
}
