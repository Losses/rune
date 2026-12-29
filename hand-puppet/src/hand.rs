//! How a hand moves. Every angle follows a goal through two smoothings and a spring that is damped
//! a little too little: it starts gently, is fast in the middle and goes a touch past where it
//! stops.

use std::f64::consts::TAU;
use std::mem;

use crate::arms::Arm;
use crate::finger::Padding;
use crate::math::{Frame, Quat, Vec3, smoothstep, vec3};
use crate::rig::{Bones, Channels, Finger, Posture, Rig, Thumb, Way};
use crate::shapes::{Digit, Shape};
use crate::style::Style;

/// The hand on the left of the picture. The other one is posed the same and drawn mirrored.
pub const LEFT: usize = 0;
pub const RIGHT: usize = 1;

pub const THUMB: usize = 0;
pub const INDEX: usize = 1;
pub const MIDDLE: usize = 2;
pub const RING: usize = 3;
pub const LITTLE: usize = 4;

/// What waves act on: six channels a digit, eight for the arm and the sideways bow of each digit.
pub mod channel {
    pub const DIGIT: usize = 6;
    pub const ARM: usize = 30;
    pub const FOLLOWED: usize = 38;
    pub const COUNT: usize = 43;

    pub const ACROSS: usize = ARM;
    pub const UP: usize = ARM + 1;
    pub const NEAR: usize = ARM + 2;
    pub const LEAN: usize = ARM + 3;
    pub const TIP: usize = ARM + 4;
    pub const TURN: usize = ARM + 5;
    pub const WRIST: usize = ARM + 6;
    pub const WRIST_ASIDE: usize = ARM + 7;

    /// The last bend of the thumb.
    pub const THUMB_TIP: usize = 5;

    /// The first bend of a finger; the thumb has none.
    pub const fn knuckle(f: usize) -> usize {
        f * DIGIT
    }
    pub const fn middle(f: usize) -> usize {
        f * DIGIT + 1
    }
    pub const fn last(f: usize) -> usize {
        f * DIGIT + 2
    }
    pub const fn spread(f: usize) -> usize {
        f * DIGIT + 3
    }
    pub const fn bow(f: usize) -> usize {
        FOLLOWED + f
    }
}

use channel::{ARM, COUNT, DIGIT, FOLLOWED};

/// The digits and, after them, the arm.
const GROUPS: usize = 6;

const fn group(g: usize) -> (usize, usize) {
    if g < 5 {
        (g * DIGIT, (g + 1) * DIGIT)
    } else {
        (ARM, FOLLOWED)
    }
}

/// How a goal is followed: how fast, and how much the spring is damped. Under 1 it overshoots.
#[derive(Clone, Copy, Debug)]
pub struct Pull {
    pub speed: f32,
    pub damping: Option<f32>,
}

impl From<f32> for Pull {
    fn from(speed: f32) -> Self {
        Self {
            speed,
            damping: None,
        }
    }
}

impl From<(f32, f32)> for Pull {
    fn from((speed, damping): (f32, f32)) -> Self {
        Self {
            speed,
            damping: Some(damping),
        }
    }
}

/// The form of a wave.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Sine,
    /// Only the half above zero.
    Above,
    /// From zero up and back.
    Bump,
}

/// What a wave does to one channel.
#[derive(Clone, Copy, Debug)]
pub struct Sway {
    channel: usize,
    amount: f32,
    late: f32,
    times: f32,
    form: Form,
}

/// The channel swings by `amount` to both sides.
pub const fn sway(channel: usize, amount: f32) -> Sway {
    Sway {
        channel,
        amount,
        late: 0.0,
        times: 1.0,
        form: Form::Sine,
    }
}

impl Sway {
    /// Starts this part of a cycle later, so that a swing runs out through the joints.
    pub const fn late(mut self, cycles: f32) -> Self {
        self.late = cycles;
        self
    }

    /// Swings this many times as fast.
    pub const fn times(mut self, times: f32) -> Self {
        self.times = times;
        self
    }

    pub const fn above(mut self) -> Self {
        self.form = Form::Above;
        self
    }

    pub const fn bump(mut self) -> Self {
        self.form = Form::Bump;
        self
    }
}

/// A swing to and fro. It is added to what the springs do, which would eat most of it.
#[derive(Clone, Debug)]
pub struct Wave {
    hz: f32,
    cycles: f32,
    parts: Vec<Sway>,
    /// Over 0 it rests at both ends, under 0 it goes at an even speed.
    hold: f32,
    /// How fast it dies away.
    decay: f32,
    start: f64,
    /// When it was told to stop.
    cut: Option<f64>,
}

pub fn wave(hz: f32, cycles: f32, parts: impl Into<Vec<Sway>>) -> Wave {
    Wave {
        hz,
        cycles,
        parts: parts.into(),
        hold: 0.0,
        decay: 0.0,
        start: 0.0,
        cut: None,
    }
}

impl Wave {
    /// How fast it dies away when it was told to stop, and after how many seconds it is gone.
    const DIES: f32 = 14.0;
    const DIES_IN: f64 = 0.6;

    pub fn hold(mut self, hold: f32) -> Self {
        self.hold = hold;
        self
    }

    pub fn decay(mut self, decay: f32) -> Self {
        self.decay = decay;
        self
    }

    fn over(&self, now: f64) -> bool {
        match self.cut {
            Some(cut) => now - cut >= Self::DIES_IN,
            None => (now - self.start) as f32 * self.hz >= self.cycles + 1.0,
        }
    }

    fn add(&self, now: f64, out: &mut [f32; COUNT]) {
        let turn = (now - self.start) as f32 * self.hz;
        // It begins to die away gently, because a kink in a wide swing is seen as a jerk.
        let left = self.cut.map_or(1.0, |cut| {
            let since = (now - cut) as f32 * Self::DIES;
            (1.0 + since) * (-since).exp()
        });
        for s in &self.parts {
            let x = (turn - s.late) * s.times;
            let end = self.cycles * s.times;
            if x <= 0.0 || x >= end {
                continue;
            }
            let (sin, cos) = (x * TAU as f32).sin_cos();
            let grown = if self.decay > 0.0 {
                smoothstep(0.0, 0.12, x) * (-x * self.decay).exp()
            } else {
                smoothstep(0.0, 0.35, x)
            } * smoothstep(end, end - 0.45, x);
            let y = if s.form == Form::Bump {
                (1.0 - cos) / 2.0
            } else if self.hold > 0.0 {
                (sin * self.hold).tanh() / self.hold.tanh()
            } else if self.hold < 0.0 {
                (-self.hold * sin).asin() / (-self.hold).asin()
            } else {
                sin
            };
            let y = if s.form == Form::Above { y.max(0.0) } else { y };
            out[s.channel] += s.amount * left * grown * y;
        }
    }
}

/// How two hands that touch meet in the middle of the picture.
#[derive(Clone, Copy, Debug, Default)]
pub struct Meeting {
    /// The hand is moved so that it touches the middle.
    pub meets: bool,
    /// The whole hand touches, and otherwise only the fingertips.
    pub whole: bool,
    /// The hand is only kept from going past the middle.
    pub wall: bool,
    /// How far cloth and flesh give way, in metres.
    pub sink: f32,
    strength: f32,
}

/// What the music adds to a hand.
#[derive(Clone, Copy, Debug, Default)]
pub struct Swing {
    pub arm: Arm,
    /// How far every digit bends, and how far it is bowed to the side, in degrees.
    pub bend: [f32; 5],
    pub bow: [f32; 5],
    /// The part of its height that the hand loses in the picture. Under 0 it gets longer.
    pub flat: f32,
}

impl Swing {
    /// The same, `strength` times as far.
    pub fn times(&self, strength: f32) -> Self {
        Self {
            arm: self.arm.map(|v| v * strength),
            bend: self.bend.map(|v| v * strength),
            bow: self.bow.map(|v| v * strength),
            flat: self.flat * strength,
        }
    }
}

/// A finger that taps on the table.
#[derive(Clone, Copy, Debug)]
struct Tap {
    until: f64,
}

/// The arm follows the taps a little.
#[derive(Clone, Copy, Debug)]
struct Give {
    goal: Arm,
    now: Arm,
    speed: Arm,
    pull: f32,
}

pub struct Hand {
    pub side: usize,
    goal: [f32; FOLLOWED],
    eased: [f32; FOLLOWED],
    eased_twice: [f32; FOLLOWED],
    now: [f32; FOLLOWED],
    speed: [f32; FOLLOWED],
    pull: [f32; GROUPS],
    damping: [f32; GROUPS],
    waves: Vec<Wave>,
    waved: [f32; COUNT],
    give: Give,
    taps: [Option<Tap>; 5],
    pub meeting: Meeting,
    /// The hand of another person: it is drawn as the other kind of hand.
    pub flipped: bool,
    /// Fingers that hold on to something do not trail behind the hand.
    pub gripping: bool,
    /// No breathing, for the moments when a finger has to hit something.
    pub steady: bool,
    /// It takes part in an act.
    pub busy: bool,
    /// How much it trembles.
    pub tremble: f32,
    trembling: f32,
    unrest: f32,
    /// What something heavy that hangs on the hand moves it by.
    pub push: Arm,
    /// What the beat of the music moves it by.
    pub swing: Swing,
    /// Where the back of the hand was, and how fast it goes along itself.
    last: Option<Vec3>,
    sweep: [f32; 2],
    trail: [f32; 2],
    /// What the index finger wears makes it thicker by so much.
    pub padding: Padding,
    /// How many times as long as always the fingers are to be. Only rubber ones stretch.
    pub stretch: f32,
    stretched: f32,
    way: Way,
    pub bones: Bones,
}

fn digit_channels(f: usize, d: Digit) -> [f32; DIGIT] {
    if f == THUMB {
        let q = Quat::euler(-d[0], -d[1], -d[2]);
        [q.x, q.y, q.z, q.w, d[3], d[4]]
    } else {
        d
    }
}

/// The posture a shape is.
pub fn posture(shape: &Shape) -> Posture {
    let [t, fingers @ ..] = shape;
    Posture {
        thumb: Thumb {
            base: Quat::euler(-t[0], -t[1], -t[2]),
            mcp: t[3],
            ip: t[4],
            bow: 0.0,
        },
        fingers: fingers.map(|[mcp, pip, dip, yaw, lean, roll]| Finger {
            mcp,
            pip,
            dip,
            yaw,
            lean,
            roll,
            bow: 0.0,
        }),
        stretch: 1.0,
    }
}

/// The frames of the forearm and the palm that an arm holds.
pub fn held(arm: &Arm) -> (Frame, Frame) {
    let [across, up, near, lean, tip, turn, wrist, aside] = *arm;
    let turned = Quat::about_z(lean) * (Quat::about_x(tip) * Quat::about_y(turn));
    let forearm = Frame::new(turned * Quat::about_x(90.0), vec3(across, up, near) * 0.001);
    let bend = Quat::about_x(wrist) * Quat::about_y(aside);
    (forearm, forearm.then(&Frame::new(bend, Vec3::ZERO)))
}

/// The bones of a hand in `shape` that `arm` holds.
pub fn posed(rig: &Rig, shape: &Shape, arm: &Arm) -> Bones {
    let (forearm, palm) = held(arm);
    rig.pose(&posture(shape), &palm, &forearm)
}

/// Slow noise about zero, a different one for every seed.
fn noise(seed: f64, t: f64) -> f32 {
    ((t * 0.9 + seed * 5.1).sin() * 0.5
        + (t * 1.61 + seed * 2.3).sin() * 0.3
        + (t * 2.7 + seed * 9.7).sin() * 0.2) as f32
}

/// How much of the way something that goes with `rate` a second covers in `dt`.
pub fn share(rate: f32, dt: f32) -> f32 {
    1.0 - (-dt * rate).exp()
}

impl Hand {
    pub fn new(style: Style, side: usize, arm: Arm, shape: &Shape) -> Self {
        let zero = [0.0; FOLLOWED];
        let mut hand = Self {
            side,
            goal: zero,
            eased: zero,
            eased_twice: zero,
            now: zero,
            speed: zero,
            pull: [11.0; GROUPS],
            damping: [0.86; GROUPS],
            waves: Vec::new(),
            waved: [0.0; COUNT],
            give: Give {
                goal: [0.0; 8],
                now: [0.0; 8],
                speed: [0.0; 8],
                pull: 14.0,
            },
            taps: [None; 5],
            meeting: Meeting::default(),
            flipped: false,
            gripping: false,
            steady: false,
            busy: false,
            tremble: 0.0,
            trembling: 0.0,
            unrest: 1.0,
            push: [0.0; 8],
            swing: Swing::default(),
            last: None,
            sweep: [0.0; 2],
            trail: [0.0; 2],
            padding: Padding::default(),
            stretch: 1.0,
            stretched: 1.0,
            way: Way::default(),
            bones: Bones::all(style, Frame::IDENTITY),
        };
        hand.set_arm(arm, 8.0.into());
        for (f, &d) in shape.iter().enumerate() {
            hand.set_digit(f, d, 11.0.into());
        }
        hand.jump();
        hand
    }

    /// 1 where the hand is drawn as it is posed, -1 where it is mirrored.
    pub fn mirror(&self) -> f32 {
        if (self.side == RIGHT) == self.flipped {
            1.0
        } else {
            -1.0
        }
    }

    /// Where the arm is on its way, without waves and breathing.
    pub fn arm(&self) -> Arm {
        std::array::from_fn(|i| self.now[ARM + i])
    }

    /// Where the arm is told to go.
    pub fn arm_goal(&self) -> Arm {
        std::array::from_fn(|i| self.goal[ARM + i])
    }

    pub fn set_digit(&mut self, f: usize, d: Digit, pull: Pull) {
        let mut to = digit_channels(f, d);
        let first = f * DIGIT;
        if f == THUMB {
            // Both signs of a quaternion are the same attitude: take the one that is nearer.
            let nearness: f32 = (0..4).map(|i| self.now[i] * to[i]).sum();
            if nearness < 0.0 {
                to[..4].iter_mut().for_each(|v| *v = -*v);
            }
        }
        self.goal[first..first + DIGIT].copy_from_slice(&to);
        self.pull[f] = pull.speed;
        self.damping[f] = pull.damping.unwrap_or(0.86);
    }

    pub fn set_arm(&mut self, arm: Arm, pull: Pull) {
        self.goal[ARM..].copy_from_slice(&arm);
        self.pull[5] = pull.speed;
        self.damping[5] = pull.damping.unwrap_or(0.80);
    }

    /// Only the sideways goal of the arm, for things that move evenly.
    pub fn slide(&mut self, across: f32) {
        self.goal[ARM] = across;
        self.pull[5] = 13.0;
        self.damping[5] = 1.0;
    }

    fn jump_group(&mut self, g: usize) {
        let (a, b) = group(g);
        for i in a..b {
            self.eased[i] = self.goal[i];
            self.eased_twice[i] = self.goal[i];
            self.now[i] = self.goal[i];
            self.speed[i] = 0.0;
        }
    }

    /// Digit `f` is where it is told to go at once.
    pub fn jump_digit(&mut self, f: usize) {
        self.jump_group(f);
    }

    /// The whole hand is where it is told to go at once.
    pub fn jump(&mut self) {
        (0..GROUPS).for_each(|g| self.jump_group(g));
        self.last = None;
    }

    /// Takes whole turns out of the arm where it is more than half a turn from `arm`, so that it
    /// goes there the short way. Nothing of it is seen.
    pub fn unwind(&mut self, arm: &Arm) {
        for c in [channel::LEAN, channel::TURN] {
            let turns = ((self.now[c] - arm[c - ARM]) / 360.0).round() * 360.0;
            for v in [
                &mut self.goal,
                &mut self.eased,
                &mut self.eased_twice,
                &mut self.now,
            ] {
                v[c] -= turns;
            }
        }
    }

    pub fn wave(&mut self, now: f64, mut wave: Wave) {
        wave.start = now;
        self.waves.push(wave);
    }

    /// Nothing pushes the arm any more. It goes on from the place it was pushed to.
    pub(crate) fn let_go(&mut self) {
        for (i, push) in self.push.iter_mut().enumerate() {
            self.now[ARM + i] += mem::take(push);
        }
    }

    /// Lets the waves run out quickly.
    pub fn hush(&mut self, now: f64) {
        for w in &mut self.waves {
            w.cut.get_or_insert(now);
        }
    }

    /// Finger `f` taps on the table until `until`; its neighbours and the arm give way a little.
    pub(crate) fn tap(&mut self, f: usize, until: f64, shape: &Shape, style: Style) {
        const TILT: [f32; 5] = [2.6, 1.8, 0.5, -1.2, -2.6];
        let bend = style.pick([30.0, 22.0], [28.0, 12.0]);
        self.taps[f] = Some(Tap { until });
        self.set_digit(f, tapping(f, shape[f], bend), (62.0, 0.95).into());
        for n in 1..5 {
            if f != THUMB && f.abs_diff(n) == 1 && self.taps[n].is_none() {
                let mut d = shape[n];
                d[0] += 5.0;
                d[1] += 4.0;
                d[2] += 2.0;
                self.set_digit(n, d, 30.0.into());
            }
        }
        self.give.goal = [0.0, -1.6, 2.2, 0.0, 1.2, TILT[f], -3.0, TILT[f] * 0.4];
        self.give.pull = 30.0;
    }

    fn lift(&mut self, f: usize, shape: &Shape) {
        self.taps[f] = None;
        for n in 0..5 {
            let beside = f != THUMB && n != THUMB && f.abs_diff(n) == 1;
            if self.taps[n].is_none() && (n == f || beside) {
                let speed = if n == f { 20.0 } else { 18.0 };
                self.set_digit(n, shape[n], (speed, 0.78).into());
            }
        }
        if self.taps.iter().all(Option::is_none) {
            self.give.goal = [0.0; 8];
            self.give.pull = 13.0;
        }
    }

    /// Whether a finger taps on the table.
    pub(crate) fn is_tapping(&self) -> bool {
        self.taps.iter().any(Option::is_some)
    }

    pub(crate) fn forget_taps(&mut self) {
        self.taps = [None; 5];
        self.give.goal = [0.0; 8];
    }

    /// One small step of the springs. `rest` is the shape fingers go back to after a tap.
    pub(crate) fn step(&mut self, now: f64, dt: f32, rest: &Shape) {
        for f in 0..5 {
            if self.taps[f].is_some_and(|t| now >= t.until) {
                self.lift(f, rest);
            }
        }
        for g in 0..GROUPS {
            let (a, b) = group(g);
            let eased = share(self.pull[g] * 2.6, dt);
            let w = self.pull[g] * 1.25;
            let (stiff, drag) = (w * w, 2.0 * self.damping[g] * w);
            for i in a..b {
                self.eased[i] += (self.goal[i] - self.eased[i]) * eased;
                self.eased_twice[i] += (self.eased[i] - self.eased_twice[i]) * eased;
                let force = stiff * (self.eased_twice[i] - self.now[i]) - drag * self.speed[i];
                self.speed[i] += force * dt;
                self.now[i] += self.speed[i] * dt;
            }
        }
        let g = &mut self.give;
        for i in 0..8 {
            let force = g.pull * g.pull * (g.goal[i] - g.now[i]) - 1.7 * g.pull * g.speed[i];
            g.speed[i] += force * dt;
            g.now[i] += g.speed[i] * dt;
        }
    }

    /// Works out the bones after the steps of a frame that took `dt`.
    pub(crate) fn pose(&mut self, rig: &Rig, now: f64, dt: f32) {
        let seed = self.side as f64 * 3.7 + 1.0;
        self.waved = [0.0; COUNT];
        self.waves.retain(|w| !w.over(now));
        for w in &self.waves {
            w.add(now, &mut self.waved);
        }
        let unrest = match (self.steady, self.busy) {
            (true, _) => 0.0,
            (false, true) => 0.45,
            (false, false) => 1.0,
        };
        self.unrest += (unrest - self.unrest) * share(6.0, dt);
        let soon = share(14.0, dt);
        let meets = if self.meeting.meets { 1.0 } else { 0.0 };
        self.meeting.strength += (meets - self.meeting.strength) * soon;
        self.trembling += (self.tremble - self.trembling) * soon;
        let arm = self.living_arm(now, seed);
        let (forearm, palm) = held(&arm);
        self.trail_behind(&palm, dt);
        self.stretched += (self.stretch - self.stretched) * soon;
        let mut posture = self.living_posture(now, seed);
        let channels = Channels {
            goal: &self.goal,
            speed: &self.speed,
        };
        rig.clear(&mut self.way, &channels, &mut posture, dt);
        self.bones = rig.pose(&posture, &palm, &forearm);
    }

    /// The arm with everything that keeps it alive: waves, breath and trembling.
    fn living_arm(&self, now: f64, seed: f64) -> Arm {
        let (unrest, tremble) = (self.unrest, self.trembling);
        let own = self.side as f64 * 0.9;
        let mut arm: Arm = std::array::from_fn(|i| {
            self.now[ARM + i]
                + self.give.now[i]
                + self.waved[ARM + i]
                + self.push[i]
                + self.swing.arm[i]
        });
        let breath = now * 1.35;
        arm[0] += noise(seed, now * 0.55) * 0.7 * unrest;
        arm[1] += (breath + own * f64::from(unrest)).sin() as f32 * 1.1 * (0.5 + 0.5 * unrest);
        arm[5] += noise(seed + 1.0, now * 0.45) * 0.9 * unrest;
        arm[6] += (breath + own - 0.8).sin() as f32 * 0.7 * unrest;
        if tremble > 0.01 {
            arm[0] += (now * 71.0 + seed).sin() as f32 * 0.45 * tremble;
            arm[1] += (now * 83.0 + seed * 2.0).sin() as f32 * 0.4 * tremble;
            arm[3] += (now * 64.0 + seed).sin() as f32 * 0.5 * tremble;
        }
        arm
    }

    /// Loose fingers trail behind a hand that is thrown about.
    fn trail_behind(&mut self, palm: &Frame, dt: f32) {
        let back = palm.at - palm.z * 0.1;
        if let Some(last) = self.last
            && dt > 0.0
        {
            let speed = palm.components((back - last) * (1.0 / dt));
            let (follow, settle) = (share(20.0, dt), share(11.0, dt));
            let loose = if self.gripping {
                0.0
            } else {
                1.0 - 0.9 * self.meeting.strength
            };
            self.sweep[0] += (speed.y - self.sweep[0]) * follow;
            self.sweep[1] += (speed.x - self.sweep[1]) * follow;
            let bend = (self.sweep[0] * 13.0).clamp(-9.0, 9.0) * loose;
            let spread = (self.sweep[1] * 6.0).clamp(-4.5, 4.5) * loose;
            self.trail[0] += (bend - self.trail[0]) * settle;
            self.trail[1] += (spread - self.trail[1]) * settle;
        }
        self.last = Some(back);
    }

    fn living_posture(&self, now: f64, seed: f64) -> Posture {
        let at = |i: usize| self.now[i] + self.waved[i];
        let base = Quat {
            x: self.now[0],
            y: self.now[1],
            z: self.now[2],
            w: self.now[3],
        };
        let thumb = Thumb {
            base: base.unit(),
            mcp: at(4) + noise(0.2 + seed, now * 0.6) * 0.8 * self.unrest + self.swing.bend[THUMB],
            ip: at(5) + self.swing.bend[THUMB],
            bow: self.waved[channel::bow(THUMB)] + self.swing.bow[THUMB],
        };
        let fingers = std::array::from_fn(|n| {
            let f = n + 1;
            let o = f * DIGIT;
            let finger = f as f64;
            let trail = if self.taps[f].is_some() {
                0.0
            } else {
                self.trail[0]
            };
            let beat = self.swing.bend[f];
            let shiver = (now * (58.0 + finger * 7.0) + finger * 2.0 + seed).sin() as f32;
            let restless = noise(finger * 0.35 + seed, now * 0.7) * 1.1 * self.unrest
                + shiver * 1.5 * self.trembling;
            Finger {
                mcp: at(o) + trail * 0.55 + restless + beat,
                pip: (at(o + 1) + trail * 0.6 + restless * 0.8 + beat).max(-4.0),
                dip: (at(o + 2) + trail * 0.4 + restless * 0.5 + beat * 0.5).max(-6.0),
                yaw: at(o + 3) + self.trail[1],
                lean: at(o + 4),
                roll: at(o + 5),
                bow: self.waved[channel::bow(f)] + self.swing.bow[f],
            }
        });
        Posture {
            thumb,
            fingers,
            stretch: self.stretched,
        }
    }

    /// Moves the hand sideways so that it touches the middle, where it reaches `reach` now.
    pub(crate) fn meet(&mut self, reach: impl FnOnce(&Bones, bool) -> f32) {
        let Meeting {
            whole,
            wall,
            sink,
            strength,
            ..
        } = self.meeting;
        if strength <= 0.005 && !wall {
            return;
        }
        let over = reach(&self.bones, wall || whole) - sink;
        let mut by = -over * strength;
        if wall {
            by -= over.max(0.0) * (1.0 - strength);
        }
        self.bones.slide(by);
    }

    pub fn forearm(&self) -> &Frame {
        self.bones.forearm()
    }
}

/// A finger that presses down on the table; the thumb presses sideways.
/// Digit `f` of `d` when it taps: `bend` is how far a finger bends at its root and in its middle.
fn tapping(f: usize, d: Digit, [root, mid]: [f32; 2]) -> Digit {
    let [a, b, c, e, g, h] = d;
    if f == THUMB {
        [a - 10.0, b + 16.0, c + 14.0, e + 14.0, g + 20.0, h]
    } else {
        [a + root, b + mid, c + mid * 0.5, e * 0.4, g, h]
    }
}
