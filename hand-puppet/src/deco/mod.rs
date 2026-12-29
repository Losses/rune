//! What the hands wear on their index fingers: a cap, a fish, a bow tie, a ruby, a tie, a scarf or
//! two eyes. Each hand wears its own.
//!
//! Everything is a net of bent surfaces that the pen of the hand draws. The tie, the scarf and the
//! tail of the fish are cloth: they have weight, catch the wind and lie on both hands.

mod bow;
mod cap;
mod eyes;
mod fish;
mod gaze;
mod lids;
mod mesh;
mod mood;
mod perch;
mod plots;
mod ribbon;
mod ruby;
mod scarf;
mod seat;
mod surroundings;
mod tie;

use std::collections::HashSet;

use bow::{Bow, Wings};
use cap::Cap;
use eyes::Eyes;
use fish::Fish;
use gaze::{Gaze, Told};
use mesh::Tailor;
use mood::{Look, Moment, Pastime};
use perch::Scene;
use ribbon::{Ribbon, Room};
use scarf::Scarf;
use seat::{NECK, Turning, faces_eye};
use surroundings::{Own, PalmField, Surroundings};
use tie::Tie;

use crate::acts::Act;
use crate::camera::{ABOVE, Camera, Framing, LOOKS_AT};
use crate::finger::{IndexFinger, Padding};
use crate::hand::{Hand, LEFT, RIGHT, share};
use crate::ink::Drawing;
use crate::math::{Vec3, smoothstep, vec3};
use crate::props::{Easel, Faces, Props};
use crate::puppet::Puppet;
use crate::raster::Body;
use crate::rig::hose;
use crate::skin::CLASSIC;
use crate::style::Style;

/// Something for an index finger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Decoration {
    #[default]
    None,
    /// A cap with a propeller.
    Cap,
    /// A salted fish that has swallowed the finger.
    Fish,
    /// A white collar with a bow tie or a tie.
    Bow,
    Tie,
    /// A ring with a ruby.
    Ruby,
    Scarf,
    /// Two eyes that look round.
    Eyes,
}

impl Decoration {
    pub const ALL: [Self; 8] = [
        Self::None,
        Self::Cap,
        Self::Fish,
        Self::Bow,
        Self::Tie,
        Self::Ruby,
        Self::Scarf,
        Self::Eyes,
    ];

    /// What it adds to the finger for things that the finger pushes.
    fn padding(self, size: f32) -> Padding {
        let [around, end] = match self {
            Self::Cap => [2.4, 1.4],
            Self::Fish => [2.8, 4.2],
            _ => [0.0; 2],
        };
        Padding {
            around: around * size,
            end: end * size,
        }
    }
}

/// How a decoration is now.
enum Thing {
    Cap(Cap),
    Fish(Fish),
    Bow(Bow),
    Tie(Tie),
    Ruby,
    Scarf(Scarf),
    Eyes(Box<Eyes>),
}

/// A decoration on a finger.
struct Worn {
    thing: Thing,
    /// It gets as large as it is with a little spring when it is put on.
    grown: f32,
    grows: f32,
    motion: Motion,
}

/// How the tip of the finger moves.
struct Motion {
    at: Vec3,
    speed: Vec3,
    /// How it is pushed, in metres a second squared.
    push: Vec3,
}

impl Motion {
    fn step(&mut self, to: Vec3, dt: f32) {
        /// The hand has not moved but jumped when it is faster, in metres a second.
        const JUMP: f32 = 5.0;
        let mut speed = (to - self.at) * (1.0 / dt);
        if speed.len() > JUMP {
            speed = Vec3::ZERO;
        }
        self.push = (speed - self.speed) * (1.0 / dt.max(0.008));
        self.speed = speed;
        self.at = to;
    }
}

/// What a hand has on: the decoration, and how that is as soon as it has been seen.
#[derive(Default)]
struct Slot {
    decoration: Decoration,
    worn: Option<Worn>,
}

/// Points on everything that is held. They are looked for now and then only.
#[derive(Default)]
struct Dust {
    points: Vec<Vec3>,
    age: f32,
}

#[derive(Default)]
pub struct Decorations {
    slots: [Slot; 2],
    field: Option<PalmField>,
    dust: [Dust; 2],
    /// When the last act was over.
    idle_since: f64,
}

/// What everything in a frame needs.
struct Stand<'a> {
    hand: usize,
    fingers: &'a [IndexFinger; 2],
    room: Room<'a>,
    around: &'a Surroundings<'a>,
    /// The time since the frame before, in seconds.
    dt: f32,
}

impl Stand<'_> {
    fn finger(&self) -> &IndexFinger {
        &self.fingers[self.hand]
    }

    /// How much something on the tip is pushed together by what is in front of it.
    fn press(&self, soft: &mut f32) {
        let finger = self.finger();
        let k = finger.fit.size;
        let before = finger.section(finger.fit.end).point(5.0 * k, 0.0, 0.0);
        let near = self.around.above(before, self.hand, Own::Outer);
        let to = 1.0 - smoothstep(0.001, 0.009 * k, near);
        *soft += (to - *soft) * share(16.0, self.dt);
    }

    fn turn(&self, turning: &mut Turning) {
        let to = faces_eye(self.finger(), self.around, self.hand, Some(turning.angle));
        turning.step(to, &NECK, self.dt);
    }
}

impl Thing {
    /// Puts it on. There is nothing to put on for [`Decoration::None`].
    fn new(decoration: Decoration, stand: &Stand) -> Option<Self> {
        let finger = stand.finger();
        let k = finger.fit.size;
        let turning = || Turning::new(faces_eye(finger, stand.around, stand.hand, None));
        Some(match decoration {
            Decoration::None => return None,
            Decoration::Cap => Self::Cap(Cap::new(finger, stand.around, stand.hand)),
            Decoration::Fish => Self::Fish(Fish {
                soft: 0.0,
                gaze: Gaze::default(),
                tilt: [0.0; 2],
                tail: Ribbon::new(fish::weave(k), &fish::hem(finger, 0.0)),
            }),
            Decoration::Bow => Self::Bow(Bow {
                turning: turning(),
                wings: Wings::default(),
            }),
            Decoration::Tie => {
                let turning = turning();
                let hem = tie::hem(finger, turning.angle);
                Self::Tie(Tie {
                    turning,
                    strip: Ribbon::new(tie::weave(k), &hem),
                })
            }
            Decoration::Ruby => Self::Ruby,
            Decoration::Scarf => {
                let turning = turning();
                let [first, second] = scarf::hems(finger, turning.angle);
                let [below, above] = scarf::weaves(k);
                Self::Scarf(Scarf {
                    turning,
                    ends: [Ribbon::new(below, &first), Ribbon::new(above, &second)],
                })
            }
            Decoration::Eyes => Self::Eyes(Box::default()),
        })
    }

    fn step(&mut self, stand: &Stand, motion: &Motion) {
        let (finger, dt) = (stand.finger(), stand.dt);
        match self {
            Self::Cap(cap) => {
                stand.press(&mut cap.soft);
                cap.step(finger, stand.around, stand.hand, dt);
            }
            Self::Fish(fish) => {
                stand.press(&mut fish.soft);
                fish.level(finger);
                let hem = fish::hem(finger, fish.soft);
                fish.tail.step(dt, &hem, &stand.room, None);
            }
            Self::Bow(bow) => {
                stand.turn(&mut bow.turning);
                let ahead = finger.section(finger.fit.end - 2.0).ahead;
                bow.wings.step(-motion.push.dot(ahead), dt);
            }
            Self::Tie(tie) => {
                stand.turn(&mut tie.turning);
                let hem = tie::hem(finger, tie.turning.angle);
                tie.strip.step(dt, &hem, &stand.room, None);
            }
            Self::Scarf(scarf) => {
                stand.turn(&mut scarf.turning);
                let [first, second] = scarf::hems(finger, scarf.turning.angle);
                let [below, above] = &mut scarf.ends;
                below.step(dt, &first, &stand.room, None);
                let lap = scarf::lap(finger.fit.size);
                above.step(dt, &second, &stand.room, Some((below, lap)));
            }
            Self::Ruby | Self::Eyes(_) => {}
        }
    }

    fn gaze(&mut self) -> Option<&mut Gaze> {
        match self {
            Self::Fish(fish) => Some(&mut fish.gaze),
            Self::Eyes(eyes) => Some(&mut eyes.gaze),
            _ => None,
        }
    }

    /// Where on the finger it is, in millimetres.
    fn seat(&self, finger: &IndexFinger) -> f32 {
        match self {
            Self::Cap(_) | Self::Eyes(_) => finger.fit.end,
            Self::Ruby => finger.fit.ring,
            _ => finger.fit.neck,
        }
    }

    fn draw(&self, tailor: &mut Tailor, finger: &IndexFinger, hand: usize) {
        match self {
            Self::Cap(cap) => cap.draw(tailor, finger, hand),
            Self::Fish(fish) => fish.draw(tailor, finger),
            Self::Bow(bow) => bow.draw(tailor, finger),
            Self::Tie(tie) => tie.draw(tailor, finger),
            Self::Ruby => ruby::draw(tailor, finger),
            Self::Scarf(scarf) => scarf.draw(tailor, finger),
            Self::Eyes(eyes) => eyes.draw(tailor, finger),
        }
    }
}

impl Decorations {
    /// Hand `h` puts on something else.
    pub fn wear(&mut self, h: usize, decoration: Decoration) {
        if self.slots[h].decoration != decoration {
            self.slots[h] = Slot {
                decoration,
                worn: None,
            };
        }
    }

    pub fn worn(&self, h: usize) -> Decoration {
        self.slots[h].decoration
    }

    /// Whether something is tied round the middle of the finger of hand `h`.
    pub(crate) fn fills_middle(&self, h: usize) -> bool {
        use Decoration::{Bow, Ruby, Scarf, Tie};
        matches!(self.worn(h), Ruby | Bow | Tie | Scarf)
    }

    /// Whether something is on the end of the finger of hand `h`.
    pub(crate) fn covers_tip(&self, h: usize) -> bool {
        use Decoration::{Cap, Eyes, Fish};
        matches!(self.worn(h), Cap | Fish | Eyes)
    }

    /// Everything goes where the hands have taken it in the last `dt` seconds.
    pub(crate) fn step(p: &mut Puppet, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        for h in [LEFT, RIGHT] {
            let size = IndexFinger::new(&p.hands[h]).fit.size;
            p.hands[h].padding = p.decorations.worn(h).padding(size);
        }
        if p.playing()
            .is_some_and(|on| !matches!(on.act, Act::Book(_)))
        {
            p.decorations.idle_since = p.now;
        }
        let there =
            [LEFT, RIGHT].map(|h| p.decorations.worn(h) != Decoration::None && !p.is_away(h));
        if there == [false; 2] {
            return;
        }
        let fingers = [LEFT, RIGHT].map(|h| IndexFinger::new(&p.hands[h]));
        let told = [LEFT, RIGHT].map(|h| told(p, &fingers, h));
        let eye = eye(p);
        let Puppet {
            decorations,
            props,
            hands,
            rig,
            cage,
            cloth,
            now,
            ..
        } = p;
        for h in [LEFT, RIGHT] {
            cloth.lay(h, &hands[h], cage, *now);
        }
        let Decorations {
            slots, field, dust, ..
        } = decorations;
        let field = field.get_or_insert_with(|| PalmField::new(rig, cage, cloth));
        let around = Surroundings::new(field, hands, props);
        for h in (0..2).filter(|&h| there[h]) {
            let necks = [0, 1].map(|h| fingers[h].section(fingers[h].fit.neck).at);
            let both = [h, h ^ 1];
            let near = |far: f32| {
                let is_near = (necks[0] - necks[1]).len() < far;
                &both[..if is_near { 2 } else { 1 }]
            };
            let stand = Stand {
                hand: h,
                fingers: &fingers,
                room: Room {
                    cloth,
                    hands: near(0.21),
                    props,
                },
                around: &around,
                dt,
            };
            let slot = &mut slots[h];
            let finger = &fingers[h];
            let tip = finger.section(finger.fit.end - 2.0).at;
            if slot.worn.is_none() {
                slot.worn = Thing::new(slot.decoration, &stand).map(|thing| Worn {
                    thing,
                    grown: 0.0,
                    grows: 0.0,
                    motion: Motion {
                        at: tip,
                        speed: Vec3::ZERO,
                        push: Vec3::ZERO,
                    },
                });
            }
            let Some(worn) = &mut slot.worn else {
                continue;
            };
            let small = dt.min(0.03);
            worn.grows += (320.0 * (1.0 - worn.grown) - 33.0 * worn.grows) * small;
            worn.grown += worn.grows * small;
            worn.motion.step(tip, dt);
            if let Some(gaze) = worn.thing.gaze() {
                let mut told = told[h];
                told.speed = worn.motion.speed;
                gaze.step(&told, dt);
            }
            worn.thing.step(&stand, &worn.motion);
            if slot.decoration == Decoration::Eyes {
                let dust = &mut dust[h];
                dust.step(props, eye, tip, finger.fit.size, dt);
                seat_eyes(slots, h, &stand, &dust.points, eye, *now);
            }
        }
    }

    pub(crate) fn draw(&self, easel: &mut Easel, p: &Puppet) {
        for (h, slot) in self.slots.iter().enumerate() {
            if p.is_away(h) {
                continue;
            }
            let Some(worn) = &slot.worn else {
                continue;
            };
            let finger = IndexFinger::new(&p.hands[h]);
            let is_grown = (worn.grown - 1.0).abs() < 0.004;
            easel.body = Body::Decoration;
            let mut tailor = Tailor {
                middle: finger.section(worn.thing.seat(&finger)).at,
                scale: if is_grown { 1.0 } else { worn.grown.max(0.02) },
                easel,
            };
            worn.thing.draw(&mut tailor, &finger, h);
        }
    }
}

/// Finds a place for the eyes on hand `h`.
fn seat_eyes(slots: &mut [Slot; 2], h: usize, stand: &Stand, dust: &[Vec3], eye: Vec3, now: f64) {
    /// Eyes on the other hand that are farther away do not matter, in metres.
    const FAR: f32 = 0.10;
    const HAND: f32 = 0.19;
    let (finger, other) = (stand.finger(), &stand.fingers[h ^ 1]);
    let tip = finger.section(finger.fit.end - 2.0).at;
    let on = |slot: &Slot| -> Vec<(Vec3, f32)> {
        let Some(Thing::Eyes(eyes)) = slot.worn.as_ref().map(|worn| &worn.thing) else {
            return Vec::new();
        };
        let place = eyes.perch.place.filter(|p| (p.middle - tip).len() < FAR);
        place.map_or(Vec::new(), |place| {
            place.eyes.into_iter().zip(eyes.perch.sizes).collect()
        })
    };
    let others = on(&slots[h ^ 1]);
    let is_near = (other.section(other.fit.end * 0.4).at - tip).len() < HAND;
    let both = [h, h ^ 1];
    let Some(Worn {
        thing: Thing::Eyes(eyes),
        ..
    }) = &mut slots[h].worn
    else {
        return;
    };
    let scene = Scene {
        hand: h,
        finger,
        around: stand.around,
        cloth: stand.room.cloth,
        hands: &both[..if is_near { 2 } else { 1 }],
        dust,
        others: &others,
        necklace: stand
            .room
            .props
            .necklace
            .seat(h)
            .map(|part| part * finger.fit.end),
        front: (eye - tip).unit(),
        now,
        wide: eyes.gaze.size,
    };
    eyes.perch.step(&scene, stand.dt);
}

/// Where the eye of the picture is.
fn eye(p: &Puppet) -> Vec3 {
    camera(p.stage.yaw.now, ABOVE + p.stage.pitch.now).eye
}

fn camera(yaw: f32, pitch: f32) -> Camera {
    Camera::new(&Framing {
        width: 900,
        height: 900,
        at: LOOKS_AT,
        aside: [0.0, 0.0],
        half_height: 0.15,
        yaw,
        pitch,
        line: 1.0,
    })
}

impl Dust {
    /// Looks for the points anew after some time. Everything `reach` metres round the tip counts.
    fn step(&mut self, props: &Props, eye: Vec3, tip: Vec3, size: f32, dt: f32) {
        const EVERY: f32 = 0.028;
        const APART: f32 = 0.004;
        const FINEST: f32 = 0.005;
        self.age -= dt;
        if self.age > 0.0 {
            return;
        }
        self.age = EVERY;
        let reach = 0.050 * (size * 0.8).max(1.0);
        let mut camera = camera(0.0, 0.0);
        camera.eye = eye;
        let mut corners = Vec::new();
        let mut easel = Easel {
            camera: &camera,
            palette: &CLASSIC.palette,
            faces: Faces::Corners(&mut corners),
            body: Body::Decoration,
            drawing: &mut Drawing::default(),
        };
        props.draw_solid(&mut easel);
        self.points.clear();
        let mut taken = HashSet::new();
        for corners in corners {
            let [a, b, c] = corners.map(|p| p - tip);
            let misses = |get: fn(Vec3) -> f32| {
                let v = [get(a), get(b), get(c)];
                v.iter().all(|v| *v > reach) || v.iter().all(|v| *v < -reach)
            };
            if misses(|p| p.x) || misses(|p| p.y) || misses(|p| p.z) {
                continue;
            }
            let long = (a - b).len().max((b - c).len()).max((c - a).len());
            let parts = (long / FINEST).ceil().clamp(1.0, 16.0) as usize;
            for i in 0..=parts {
                for j in 0..=parts - i {
                    let (u, v) = (i as f32 / parts as f32, j as f32 / parts as f32);
                    let p = a * (1.0 - u - v) + b * u + c * v;
                    if p.x.abs().max(p.y.abs()).max(p.z.abs()) > reach {
                        continue;
                    }
                    let at = p + tip;
                    let cell = [at.x, at.y, at.z].map(|v| (v / APART).round() as i32);
                    if taken.insert(cell) {
                        self.points.push(at);
                    }
                }
            }
        }
    }
}

/// The mood of hand `h` and which way its eyes look.
fn told(p: &Puppet, fingers: &[IndexFinger; 2], h: usize) -> Told {
    let taps = [LEFT, RIGHT].map(|h| p.hands[h].is_tapping());
    let moment = Moment {
        now: p.now,
        idle_since: p.decorations.idle_since,
        playing: p.playing(),
        actor: p.actor,
        thrown: p.thrown,
        pastime: [LEFT, RIGHT].map(|h| {
            if taps[h] {
                Pastime::Taps
            } else if taps[h ^ 1] {
                Pastime::WatchesTaps
            } else if p.grooves && h == p.lead {
                Pastime::Grooves
            } else {
                Pastime::Waits
            }
        }),
    };
    let (mood, look) = moment.mood(h);
    let end = |h: usize| {
        let finger: &IndexFinger = &fingers[h];
        finger.section(finger.fit.end)
    };
    let own = fingers[h].section(fingers[h].fit.end - 2.0);
    let to = |at: Vec3| {
        const TOO_NEAR: f32 = 0.012;
        let way = at - own.at;
        if way.len() < TOO_NEAR {
            vec3(0.0, -0.6, 0.0)
        } else {
            way.unit()
        }
    };
    let outward = if h == RIGHT { 1.0 } else { -1.0 };
    let way = match look {
        Look::You => Vec3::ZERO,
        Look::Up => vec3(0.0, 1.0, 0.0),
        Look::Down => vec3(0.0, -1.0, 0.0),
        Look::Out => vec3(outward, 0.0, 0.0),
        Look::In => vec3(-outward, 0.0, 0.0),
        Look::Ahead => own.ahead,
        Look::OtherAhead => end(h ^ 1).ahead,
        Look::Thumb => to(thumb(&p.hands[h])),
        Look::Other => to(end(h ^ 1).at),
        Look::Pen => to(p
            .props
            .pencil
            .point()
            .unwrap_or_else(|| thumb(&p.hands[p.actor]))),
    };
    let features = if p.decorations.worn(h) == Decoration::Fish {
        mood.on_a_fish()
    } else {
        mood.features()
    };
    Told {
        mood,
        features,
        way,
        at_you: look == Look::You,
        speed: Vec3::ZERO,
        hand: h,
        now: p.now,
    }
}

/// The tip of the thumb.
fn thumb(hand: &Hand) -> Vec3 {
    const TIP_JOINT: usize = 4;
    let bone = match hand.bones.style {
        Style::Dress => TIP_JOINT,
        Style::Toon => hose::section(0, hose::THUMB_RINGS.len() - 3),
    };
    hand.bones[bone].at.sided(hand.mirror())
}
