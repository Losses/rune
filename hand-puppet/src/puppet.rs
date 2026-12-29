//! The puppet: two hands, what they hold, the eye that looks at them and the cues of the act that
//! is on.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::acts::{Act, Throw};
use crate::arms::{self, Arm, Arms};
use crate::cloth::Cloth;
use crate::deco::Decorations;
use crate::glove::{Cage, Reach, Topology};
use crate::hand::{Hand, LEFT, RIGHT, posed, share};
use crate::props::Props;
use crate::rig::{Bones, Rig};
use crate::shapes::{Shape, Shapes};
use crate::style::Style;
use crate::touch::fingertips;

/// The longest time that is caught up with after a pause, in seconds.
const CATCH_UP: f64 = 0.1;
const STEPS_PER_SECOND: f64 = 480.0;
/// How far under the lower edge of the picture nothing of a hand is seen, in millimetres.
const BELOW: f32 = 150.0;
/// How far from the middle between the two hands the middle of a resting hand is, in metres.
const HANGS: f32 = 0.093;

type Deed = Box<dyn FnOnce(&mut Puppet) + Send>;

/// Something that happens at a time.
struct Cue {
    time: f64,
    order: u64,
    deed: Deed,
}

impl PartialEq for Cue {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}

impl Eq for Cue {}

impl PartialOrd for Cue {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// The earliest cue is the greatest, and of two at the same time the one that was given first.
impl Ord for Cue {
    fn cmp(&self, o: &Self) -> Ordering {
        o.time.total_cmp(&self.time).then(o.order.cmp(&self.order))
    }
}

/// A value on a spring that does not overshoot.
#[derive(Clone, Copy, Debug, Default)]
pub struct Glide {
    pub goal: f32,
    pub now: f32,
    speed: f32,
}

impl Glide {
    fn step(&mut self, w: f32, dt: f32) {
        self.speed += (w * w * (self.goal - self.now) - 2.0 * w * self.speed) * dt;
        self.now += self.speed * dt;
    }
}

/// How the eye goes round the hands during an act.
#[derive(Clone, Copy, Debug)]
pub struct Stage {
    /// How far the eye goes round the hands and above them, in radians.
    pub yaw: Glide,
    pub pitch: Glide,
    /// How far to the right of the middle between the hands the picture has its own, in metres.
    pub across: Glide,
    /// How much more room there is at each side and above, in metres.
    pub beside: Glide,
    pub above: Glide,
    pub(crate) pace: f32,
}

/// The light in the room: -1 is dark, 0 is as always and more is a lamp that shines.
#[derive(Clone, Copy, Debug)]
pub struct Light {
    pub now: f32,
    pub(crate) goal: f32,
    pub(crate) pace: f32,
}

/// The act that is on.
#[derive(Clone, Copy, Debug)]
pub struct Playing {
    pub act: Act,
    pub began: f64,
    pub until: f64,
}

pub struct Puppet {
    pub style: Style,
    pub(crate) shapes: &'static Shapes,
    pub(crate) arms: &'static Arms,
    pub(crate) now: f64,
    cues: BinaryHeap<Cue>,
    cues_given: u64,
    pub hands: [Hand; 2],
    pub props: Props,
    pub decorations: Decorations,
    pub stage: Stage,
    pub light: Light,
    /// The hand that does the acts for one hand.
    pub lead: usize,
    /// Only the lead hand is there, and the other one comes for the acts that take both.
    alone: bool,
    /// The other hand has nothing to do in the act that is on and stays away.
    pub(crate) partner_away: bool,
    /// The lead hand moves with the music between the acts.
    pub grooves: bool,
    /// How long a beat of the music is, in seconds. The steps of a dance go with it.
    pub beat: f64,
    /// How far the puppet has walked to the right, in metres. Whoever shows the picture moves it.
    pub travel: f32,
    /// How far it may walk to the left and to the right, in metres.
    pub leeway: [f32; 2],
    /// What [`Self::travel`] was when a walk began.
    pub(crate) travel_from: f32,
    /// Where the hands are between the acts.
    rest: [Arm; 2],
    /// The shapes that they have there.
    rest_shape: [Shape; 2],
    /// The lower edge of the picture, in millimetres.
    pub floor: f32,
    playing: Option<Playing>,
    /// The hand that does the act that is on. The other one watches or helps.
    pub(crate) actor: usize,
    /// What the hands threw in the last game of rock, paper, scissors.
    pub(crate) thrown: [Throw; 2],
    /// How many games of rock, paper, scissors there were.
    pub(crate) rounds: usize,
    /// How many phrases of poses there were, and where in the book the next one goes on.
    pub(crate) phrases: usize,
    pub(crate) page: usize,
    pub(crate) rig: Rig,
    reach: Reach,
    /// A cage only to measure with.
    pub(crate) cage: Cage,
    pub(crate) cloth: Cloth,
    /// What is done when the thread between two hands is taut.
    on_taut: Option<Deed>,
}

impl Puppet {
    pub fn new(style: Style) -> Self {
        let topology = Topology::new(style);
        let shapes = style.shapes();
        let rest = arms::REST;
        let rig = Rig::new(style);
        let cage = Cage::new(&topology);
        Self {
            style,
            shapes,
            arms: style.arms(),
            now: 0.0,
            cues: BinaryHeap::new(),
            cues_given: 0,
            hands: [LEFT, RIGHT].map(|h| Hand::new(style, h, rest[h], shapes.rest(h))),
            props: Props::new(&rig),
            decorations: Decorations::default(),
            stage: Stage {
                yaw: Glide::default(),
                pitch: Glide::default(),
                across: Glide::default(),
                beside: Glide::default(),
                above: Glide::default(),
                pace: 7.0,
            },
            light: Light {
                now: 0.0,
                goal: 0.0,
                pace: 6.0,
            },
            lead: RIGHT,
            alone: false,
            partner_away: false,
            grooves: false,
            beat: 0.5,
            travel: 0.0,
            leeway: [0.0, 0.0],
            travel_from: 0.0,
            rest,
            rest_shape: [LEFT, RIGHT].map(|h| *shapes.rest(h)),
            floor: -132.0,
            playing: None,
            actor: RIGHT,
            thrown: [Throw::Rock; 2],
            rounds: 0,
            phrases: 0,
            page: 0,
            rig,
            reach: Reach::new(&topology),
            cloth: Cloth::new(&topology, &cage),
            cage,
            on_taut: None,
        }
    }

    /// Seconds since the puppet was made.
    pub fn time(&self) -> f64 {
        self.now
    }

    /// Where hand `h` is between the acts.
    pub fn rest(&self, h: usize) -> &Arm {
        &self.rest[h]
    }

    /// Changes where hand `h` is between the acts. It goes there after the act that is on.
    pub fn set_rest(&mut self, h: usize, arm: Arm) {
        self.rest[h] = arm;
        if !self.hands[h].busy {
            self.hands[h].set_arm(arm, 8.0.into());
        }
    }

    /// The shape of hand `h` between the acts.
    pub(crate) fn rest_shape(&self, h: usize) -> &Shape {
        &self.rest_shape[h]
    }

    /// From now on hand `h` is held like this between the acts. A hand that is free goes there with
    /// `speed`.
    pub(crate) fn hold(&mut self, h: usize, arm: Arm, shape: &Shape, speed: f32) {
        self.rest[h] = arm;
        self.rest_shape[h] = *shape;
        if !self.hands[h].busy {
            self.hands[h].unwind(&arm);
            self.hands[h].set_arm(arm, (speed, 0.8).into());
            for (f, &d) in shape.iter().enumerate() {
                self.hands[h].set_digit(f, d, (speed * 1.5).into());
            }
        }
    }

    /// Hand `h` is held as always between the acts.
    pub(crate) fn hang(&mut self, h: usize) {
        self.hold(h, arms::REST[h], self.shapes.rest(h), 8.0);
    }

    /// From now on only the lead hand is there. The other one waits under the picture until an act
    /// takes both.
    pub fn stay_alone(&mut self) {
        self.alone = true;
        self.partner_away = true;
        let partner = self.lead ^ 1;
        let mut below = self.rest[partner];
        below[1] = self.out_of_sight();
        self.rest[partner] = below;
        self.hands[partner].set_arm(below, 8.0.into());
        self.hands[partner].jump();
        self.stage.across.goal = self.middle();
        self.stage.across.now = self.stage.across.goal;
    }

    /// Where the middle of the picture is between the acts, in metres: at the lead hand when that
    /// is alone, and otherwise between the two.
    fn middle(&self) -> f32 {
        if self.alone {
            -self.hands[self.lead].mirror() * HANGS
        } else {
            0.0
        }
    }

    /// How far down a hand is out of the picture, in millimetres.
    pub fn out_of_sight(&self) -> f32 {
        (self.floor - BELOW).min(-330.0)
    }

    /// Whether hand `h` waits out of sight because the act takes only the other one.
    pub(crate) fn is_away(&self, h: usize) -> bool {
        self.partner_away && h != self.lead
    }

    /// The act that is on, and nothing after its end.
    pub fn playing(&self) -> Option<&Playing> {
        self.playing.as_ref().filter(|p| self.now < p.until)
    }

    /// Begins an act, whatever is on, and says how long it takes in seconds.
    pub fn play(&mut self, act: Act) -> f64 {
        let on = self.playing.map(|p| p.act);
        if matches!((on, act), (Some(Act::Book(_)), Act::Book(_))) {
            // The poses of the book follow each other without a rest between them.
            self.break_off();
        } else {
            self.calm();
        }
        self.partner_away = self.alone && !act.takes_both();
        let took = act.perform(self);
        if self.partner_away {
            // There is room for one hand, and a little more where the picture gives way.
            self.stage.across.goal *= 1.0 - act.leans_over() * 0.001 / HANGS;
        } else {
            let [beside, above] = act.room(self.style);
            self.stage.across.goal = 0.0;
            self.stage.beside.goal = beside * 0.001;
            self.stage.above.goal = above * 0.001;
        }
        self.at(took - 0.3, |p| {
            p.stage.across.goal = p.middle();
            p.stage.beside.goal = 0.0;
            p.stage.above.goal = 0.0;
        });
        self.playing = Some(Playing {
            act,
            began: self.now,
            until: self.now + took,
        });
        took
    }

    /// Breaks off the act that is on: the hands go back to rest the short way and put down what they
    /// hold.
    pub fn calm(&mut self) {
        for h in [LEFT, RIGHT] {
            let rest = self.rest[h];
            self.hands[h].unwind(&rest);
        }
        self.break_off();
    }

    fn break_off(&mut self) {
        self.cues.clear();
        self.playing = None;
        self.on_taut = None;
        self.props.put_down();
        self.stage.yaw.goal = 0.0;
        self.stage.pitch.goal = 0.0;
        self.stage.across.goal = self.middle();
        self.stage.beside.goal = 0.0;
        self.stage.above.goal = 0.0;
        self.light.goal = 0.0;
        self.light.pace = 6.0;
        let hidden = self.out_of_sight();
        for h in [LEFT, RIGHT] {
            let rest = self.rest[h];
            let hand = &mut self.hands[h];
            hand.let_go();
            hand.tremble = 0.0;
            hand.meeting.meets = false;
            hand.meeting.wall = false;
            hand.meeting.whole = false;
            hand.meeting.sink = 0.0;
            hand.gripping = false;
            hand.steady = false;
            hand.stretch = 1.0;
            if hand.flipped {
                let mut below = rest;
                below[1] += hidden;
                hand.flipped = false;
                hand.set_arm(below, 8.0.into());
                hand.jump();
            }
            hand.hush(self.now);
            if hand.busy {
                hand.set_arm(rest, (9.0, 0.9).into());
                for (f, &d) in self.rest_shape[h].iter().enumerate() {
                    hand.set_digit(f, d, 11.0.into());
                }
            }
            hand.forget_taps();
            hand.busy = false;
        }
    }

    /// Finger `f` of a resting hand taps on the table for `length` seconds.
    pub fn tap(&mut self, h: usize, f: usize, length: f64) {
        if !self.hands[h].busy {
            self.hands[h].tap(
                f,
                self.now + length.max(0.08),
                &self.rest_shape[h],
                self.style,
            );
        }
    }

    /// `deed` is done `after` seconds from now.
    pub(crate) fn at(&mut self, after: f64, deed: impl FnOnce(&mut Self) + Send + 'static) {
        self.cues_given += 1;
        self.cues.push(Cue {
            time: self.now + after,
            order: self.cues_given,
            deed: Box::new(deed),
        });
    }

    /// Lets `dt` seconds pass.
    pub fn advance(&mut self, dt: f64) {
        let passed = dt.min(CATCH_UP);
        let steps = (passed * STEPS_PER_SECOND).ceil().max(1.0);
        let step = passed / steps;
        for _ in 0..steps as usize {
            self.now += step;
            while self.cues.peek().is_some_and(|c| c.time <= self.now) {
                if let Some(cue) = self.cues.pop() {
                    (cue.deed)(self);
                }
            }
            let small = step as f32;
            for h in [LEFT, RIGHT] {
                self.hands[h].step(self.now, small, &self.rest_shape[h]);
            }
            let stage = &mut self.stage;
            stage.yaw.step(stage.pace, small);
            stage.pitch.step(stage.pace, small);
            stage.across.step(7.0, small);
            stage.beside.step(7.0, small);
            stage.above.step(7.0, small);
        }
        let dt = passed as f32;
        let Self {
            hands,
            reach,
            cage,
            rig,
            now,
            ..
        } = self;
        for hand in hands {
            hand.pose(rig, *now, dt);
            hand.meet(|bones, whole| measure(reach, cage, bones, whole));
        }
        Decorations::step(self, dt);
        Props::step(self, dt);
        let light = &mut self.light;
        light.now += (light.goal - light.now) * share(light.pace, dt);
        if light.now.abs() < 0.004 && light.goal == 0.0 {
            light.now = 0.0;
        }
    }

    /// The light in the room goes to `goal` with `pace` a second.
    pub(crate) fn shine(&mut self, goal: f32, pace: f32) {
        self.light.goal = goal;
        self.light.pace = pace;
    }

    /// The switch on the wall has gone over. A light that comes on dazzles for a moment.
    pub(crate) fn light_switched(&mut self, on: bool) {
        if on {
            self.shine(0.72, 55.0);
            self.at(0.13, |p| p.shine(0.0, 5.0));
        } else {
            self.shine(-1.0, 26.0);
        }
    }

    /// `deed` is done as soon as the thread between two hands is taut.
    pub(crate) fn when_taut(&mut self, deed: impl FnOnce(&mut Self) + Send + 'static) {
        self.props.necklace.watched = true;
        self.on_taut = Some(Box::new(deed));
    }

    pub(crate) fn necklace_is_taut(&mut self) {
        self.props.necklace.watched = false;
        if let Some(deed) = self.on_taut.take() {
            deed(self);
        }
    }

    /// The bones of a hand in `shape` that `arm` holds.
    pub(crate) fn bones(&self, shape: &Shape, arm: &Arm) -> Bones {
        posed(&self.rig, shape, arm)
    }

    /// The left, right, lower and upper edge of a hand in the picture, in millimetres.
    pub(crate) fn extent(&mut self, shape: &Shape, arm: &Arm) -> [f32; 4] {
        const EYE: f32 = 1.05;
        let bones = self.bones(shape, arm);
        self.cage.drape(&bones, 1.0);
        let mut out = [f32::MAX, f32::MIN, f32::MAX, f32::MIN];
        for p in self.cage.points() {
            let scale = 1000.0 * EYE / (EYE - p[2]);
            let (x, y) = (p[0] * scale, p[1] * scale);
            out = [out[0].min(x), out[1].max(x), out[2].min(y), out[3].max(y)];
        }
        out
    }

    /// How far across the whole hand reaches, in metres.
    pub(crate) fn breadth(&mut self, shape: &Shape, arm: &Arm) -> f32 {
        let bones = self.bones(shape, arm);
        measure(&self.reach, &mut self.cage, &bones, true)
    }
}

/// The largest x of a hand, in metres: of all of it, or of its fingertips. The fingers of the toon
/// glove are so thick that all of it counts always.
fn measure(reach: &Reach, cage: &mut Cage, bones: &Bones, whole: bool) -> f32 {
    cage.drape(bones, 1.0);
    let cloth = reach.across(cage) - bones.style.pick(0.0002, 0.00025);
    if whole || bones.style == Style::Toon {
        return cloth;
    }
    // Where a fingertip is what reaches farthest, the cloth knows better where it ends.
    let tips = fingertips(bones);
    if (cloth - tips).abs() < 0.0045 {
        cloth
    } else {
        tips
    }
}
