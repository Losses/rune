//! A string of pearls. The pearls are small at one side and large and heavy at the other; the
//! thread between them neither gives nor bends sharply. Nobody turns it: it goes where fingers
//! that hold it or wear it take it.

use std::array::from_fn;
use std::f64::consts::{PI, TAU};

use super::easel::{Easel, Tone, pen, round, trace};
use super::grow;
use super::whirl::Whirl;
use crate::cloth::{Around, Cloth};
use crate::finger::IndexFinger;
use crate::hand::{Hand, LEFT, RIGHT};
use crate::math::{Vec3, vec3};
use crate::raster::Body;
use crate::rig::Rig;
use crate::touch::between;

/// How many pearls there are. The first is the smallest and the one across from it the largest.
pub const PEARLS: usize = 32;
/// The largest pearl.
pub const LARGEST: usize = PEARLS / 2;

/// Small steps a second, and how often each of them makes the thread right again.
const STEPS: f64 = 840.0;
const ROUNDS: usize = 14;
/// How the pearls are slowed: by the thread in their holes, by the air and by the cloth of the
/// finger, along it and round it.
const STIFF: f64 = 0.02;
const AIR: f64 = 0.6;
const GRIP: f64 = 3.0;
const SLIP: f64 = 0.10;
const WEIGHT: f64 = 9.8;

type Point = [f64; 3];

fn wide(v: Vec3) -> Point {
    [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
}

fn narrow(p: Point) -> Vec3 {
    vec3(p[0] as f32, p[1] as f32, p[2] as f32)
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn len(a: Point) -> f64 {
    dot(a, a).sqrt()
}

/// Adds `by * k` to `a`.
fn push(a: &mut Point, by: Point, k: f64) {
    a[0] += by[0] * k;
    a[1] += by[1] * k;
    a[2] += by[2] * k;
}

fn mix(a: Point, b: Point, t: f64) -> Point {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// How large the pearls are.
#[derive(Clone, Copy, Debug)]
struct Pearls {
    /// In metres.
    radii: [f64; PEARLS],
    /// The length of the thread from each pearl to the next one.
    gaps: [f64; PEARLS],
}

impl Pearls {
    fn new(size: f64) -> Self {
        let radii = from_fn(|i| {
            let s = (PI * i as f64 / PEARLS as f64).sin();
            (2.9 + 2.7 * s * s) * 0.001 * size
        });
        Self {
            radii,
            gaps: from_fn(|i| (radii[i] + radii[(i + 1) % PEARLS]) * 0.985),
        }
    }

    /// Half the length of the thread.
    fn half(&self) -> f64 {
        self.gaps[..LARGEST].iter().sum()
    }

    /// How heavy pearl `i` is next to the smallest one.
    fn weight(&self, i: usize) -> f64 {
        (self.radii[i] / self.radii[0]).powi(2)
    }
}

/// Two fingers that hold a pearl.
#[derive(Clone, Copy, Debug)]
struct Pinch {
    hand: usize,
    pearl: usize,
    age: f64,
    /// How far the pearl was from the fingers when they closed.
    off: Point,
    was: Point,
}

/// The index finger as rings along it that the pearls roll on.
#[derive(Clone)]
struct Rail {
    middle: [Point; Self::RINGS],
    ahead: [Point; Self::RINGS],
    back: [Point; Self::RINGS],
    aside: [Point; Self::RINGS],
    /// How thick the finger is round each ring, from its back towards the thumb.
    thick: [[f64; Self::AROUND + 1]; Self::RINGS],
    thickest: f64,
}

impl Rail {
    const RINGS: usize = 15;
    const AROUND: usize = 16;

    fn new(hand: &Hand) -> Self {
        let finger = IndexFinger::new(hand);
        let mut out = Self {
            middle: [[0.0; 3]; Self::RINGS],
            ahead: [[0.0; 3]; Self::RINGS],
            back: [[0.0; 3]; Self::RINGS],
            aside: [[0.0; 3]; Self::RINGS],
            thick: [[0.0; Self::AROUND + 1]; Self::RINGS],
            thickest: 0.0,
        };
        for k in 0..Self::RINGS {
            let d = finger.fit.end * (0.10 + 0.88 * k as f32 / (Self::RINGS - 1) as f32);
            let section = finger.section(d);
            out.middle[k] = wide(section.at);
            out.ahead[k] = wide(section.ahead);
            out.back[k] = wide(section.back);
            out.aside[k] = wide(section.aside);
            for (a, thick) in out.thick[k].iter_mut().enumerate() {
                let angle = a as f64 / Self::AROUND as f64 * TAU;
                *thick = f64::from(finger.thickness(d, angle as f32));
                out.thickest = out.thickest.max(*thick);
            }
        }
        out
    }

    /// How thick the finger is at ring `k` in the direction `way`, which is across it.
    fn thickness(&self, k: usize, way: Point) -> f64 {
        let angle = dot(way, self.aside[k]).atan2(dot(way, self.back[k]));
        let at = angle.rem_euclid(TAU) / TAU * Self::AROUND as f64;
        let i = (at as usize).min(Self::AROUND - 1);
        let t = at - i as f64;
        self.thick[k][i] * (1.0 - t) + self.thick[k][i + 1] * t
    }
}

/// The necklace on an index finger, and how it goes round it.
pub(super) struct Worn {
    hand: usize,
    age: f64,
    /// For this long it goes with the hand as one piece.
    settles: f64,
    /// The ring of the finger it lies in.
    seat: usize,
    was: Option<Rail>,
    /// How far it has gone round, in radians, and how fast it goes.
    pub angle: f64,
    pub speed: f64,
    /// How far its weight is from the finger, in metres.
    pub reach: f64,
    /// The way down across the finger, the way across both and the way of the finger.
    pub down: Point,
    pub across: Point,
    pub ahead: Point,
}

/// What a pearl feels of the finger in one small step.
#[derive(Clone, Copy, Default)]
struct Contact {
    /// The ring of the finger it is at.
    ring: Option<usize>,
    /// How far it has been pushed out of the finger, and which way.
    pushed: f64,
    normal: Point,
    beside: bool,
}

pub struct Necklace {
    pearls: Pearls,
    pub shown: bool,
    grown: f32,
    now: Vec<Point>,
    before: Vec<Point>,
    pinches: Vec<Pinch>,
    worn: Option<Worn>,
    /// The hand that keeps it going round.
    pub(super) whirl: Option<Whirl>,
    /// A hand the pearls do not feel, while its fingers reach round one of them.
    pub ghost: Option<usize>,
    /// Somebody wants to know when the thread between two hands is taut.
    pub watched: bool,
    small: f64,
    held: [f64; PEARLS],
    around: Vec<Around>,
}

fn pinched(hand: &Hand) -> Point {
    wide(between(&hand.bones).sided(hand.mirror()))
}

impl Necklace {
    /// `size` is how large the pearls are, 1 for as large as usual.
    pub(super) fn new(size: f64) -> Self {
        Self {
            pearls: Pearls::new(size),
            shown: false,
            grown: 0.0,
            now: Vec::new(),
            before: Vec::new(),
            pinches: Vec::new(),
            worn: None,
            whirl: None,
            ghost: None,
            watched: false,
            small: 0.0,
            held: [0.0; PEARLS],
            around: Vec::new(),
        }
    }

    /// Half the length of the necklace, in metres.
    pub fn half_length(&self) -> f32 {
        self.pearls.half() as f32
    }

    /// Where pearl `i` is.
    pub fn pearl(&self, i: usize) -> Option<Vec3> {
        self.now.get(i).copied().map(narrow)
    }

    /// The necklace hangs from the fingers of `h`, which hold the smallest pearl.
    pub fn hang(&mut self, h: usize, hand: &Hand) {
        let at = pinched(hand);
        let half = self.pearls.half();
        self.shown = true;
        self.lay((0..PEARLS).map(|j| {
            let u = j as f64 / PEARLS as f64;
            let down = if u < 0.5 { u * 2.0 } else { 2.0 - u * 2.0 };
            let aside = (u * TAU).sin() * 0.017;
            [at[0] + aside, at[1] - down * half * 0.93, at[2]]
        }));
        self.worn = None;
        self.pinches = vec![Pinch {
            hand: h,
            pearl: 0,
            age: 9.0,
            off: [0.0; 3],
            was: at,
        }];
    }

    fn lay(&mut self, pearls: impl Iterator<Item = Point>) {
        self.now.clear();
        self.now.extend(pearls);
        self.before.clone_from(&self.now);
        self.held = [0.0; PEARLS];
        self.small = 0.0;
    }

    /// The fingers of `h` close on pearl `i`.
    pub fn hold(&mut self, h: usize, hand: &Hand, i: usize) {
        let Some(&pearl) = self.now.get(i) else {
            return;
        };
        let at = pinched(hand);
        self.pinches.push(Pinch {
            hand: h,
            pearl: i,
            age: 0.0,
            off: sub(pearl, at),
            was: at,
        });
    }

    /// The fingers of `h` let go.
    pub fn let_go(&mut self, h: usize) {
        self.pinches.retain(|p| p.hand != h);
    }

    /// The necklace hangs over the index finger of `h`, `along` of the way to its tip, and goes
    /// with it for the first `settles` seconds.
    pub fn wear(&mut self, h: usize, hand: &Hand, along: f64, settles: f64) {
        let rail = Rail::new(hand);
        let seat = (along * (Rail::RINGS - 1) as f64).round() as usize;
        let ahead = narrow(rail.ahead[seat]);
        let aside = vec3(0.0, 1.0, 0.0).cross(ahead).unit();
        let up = ahead.cross(aside).unit();
        let (from, aside, up) = (rail.middle[seat], wide(aside), wide(up));
        let over = rail.thickest + self.pearls.radii[0] * 1.05;
        let quarter = over * PI / 2.0;
        let gaps = self.pearls.gaps;
        let all: f64 = gaps.iter().sum();
        let straight = (all / 2.0 - 2.0 * quarter).max(0.0);
        // Over the back of the finger, straight down on both sides and round again below.
        let mut gone = 0.0;
        self.shown = true;
        self.lay((0..PEARLS).map(|i| {
            let (side, d) = if gone < all / 2.0 {
                (1.0, gone)
            } else {
                (-1.0, all - gone)
            };
            let (a, b) = if d < quarter {
                let (sin, cos) = (d / over).sin_cos();
                (sin * over, cos * over)
            } else if d < quarter + straight {
                (over, quarter - d)
            } else {
                let (sin, cos) = ((d - quarter - straight) / over).sin_cos();
                (cos * over, -straight - sin * over)
            };
            gone += gaps[i];
            let mut p = from;
            push(&mut p, aside, a * side);
            push(&mut p, up, b);
            p
        }));
        self.pinches.clear();
        self.worn = Some(Worn {
            hand: h,
            age: 0.0,
            settles,
            seat,
            was: None,
            angle: 0.0,
            speed: 0.0,
            reach: 0.0,
            down: [0.0; 3],
            across: [0.0; 3],
            ahead: [0.0; 3],
        });
    }

    /// `hand` swings the necklace round its finger from now on. `way` is 1 or -1.
    pub fn start_whirl(&mut self, way: f64) {
        self.whirl = Some(Whirl::new(way));
    }

    pub(super) fn is_worn(&self) -> bool {
        self.worn.is_some()
    }

    /// How far from its first joint the index finger of `h` has the necklace round it, as a part
    /// of its length.
    pub(crate) fn seat(&self, h: usize) -> Option<f32> {
        let worn = self.worn.as_ref()?;
        let ring = worn.seat as f32 / (Rail::RINGS - 1) as f32;
        (worn.hand == h && self.shown).then_some(0.10 + 0.88 * ring)
    }

    /// The hand slows the necklace down.
    pub fn calm_whirl(&mut self) {
        if let Some(w) = &mut self.whirl {
            w.calm();
        }
    }

    pub fn stop_whirl(&mut self) {
        self.whirl = None;
    }

    pub(super) fn put_down(&mut self) {
        self.shown = false;
        self.ghost = None;
        self.watched = false;
        self.whirl = None;
    }

    /// Says when the thread between two hands has just become taut.
    pub(super) fn step(
        &mut self,
        hands: &mut [Hand; 2],
        cloth: &mut Cloth,
        lay: impl FnMut(&mut Cloth, usize, &Hand),
        rig: &Rig,
        dt: f32,
    ) -> bool {
        grow(&mut self.grown, self.shown, dt, 30.0, 24.0);
        if self.grown <= 0.02 && !self.shown {
            self.pinches.clear();
            self.now.clear();
            self.before.clear();
            self.worn = None;
            return false;
        }
        if self.now.is_empty() || dt <= 0.0 {
            return false;
        }
        let dt = f64::from(dt).min(0.05);
        self.swing(hands, cloth, lay, dt);
        if let Some(worn) = &mut self.worn {
            worn.measure(&self.now, &self.pearls, &hands[worn.hand], dt);
            if let Some(whirl) = &mut self.whirl {
                whirl.lead(worn, &mut hands[worn.hand], rig, dt);
            }
        }
        self.is_taut()
    }

    fn is_taut(&mut self) -> bool {
        let taut = self.watched
            && matches!(self.pinches[..], [a, b, ..]
                if len(sub(self.now[a.pearl], self.now[b.pearl]))
                    > self.pearls.half() * 0.985);
        if taut {
            self.watched = false;
        }
        taut
    }

    /// Finds the cloth around each pearl.
    fn feel(
        &mut self,
        hands: &[Hand; 2],
        cloth: &mut Cloth,
        mut lay: impl FnMut(&mut Cloth, usize, &Hand),
        dt: f64,
    ) {
        const REACH: f64 = 0.011;
        let (felt, farthest): (&[usize], f64) = match (&self.worn, self.ghost) {
            (Some(w), _) => (&[[LEFT], [RIGHT]][w.hand], 0.012),
            (None, Some(ghost)) => (&[[RIGHT], [LEFT]][ghost], 0.035),
            (None, None) => (&[LEFT, RIGHT], 0.035),
        };
        for &h in felt {
            lay(cloth, h, &hands[h]);
        }
        let steps = small_steps(dt);
        self.around.resize_with(PEARLS, Around::default);
        for (i, around) in self.around.iter_mut().enumerate() {
            let goes = len(sub(self.now[i], self.before[i])) * steps;
            let reach = self.pearls.radii[i] + goes.min(farthest) + REACH;
            cloth.around(felt, self.now[i], reach, around);
        }
    }

    fn swing(
        &mut self,
        hands: &[Hand; 2],
        cloth: &mut Cloth,
        lay: impl FnMut(&mut Cloth, usize, &Hand),
        dt: f64,
    ) {
        let steps = small_steps(dt);
        let h = dt / steps;
        self.match_speed(h);
        let pins: Vec<(Pinch, Point)> = self
            .pinches
            .iter()
            .map(|p| (*p, pinched(&hands[p.hand])))
            .collect();
        let pearls = self.pearls;
        let thread = Thread::new(pearls, &pins);
        let mut rail = self.worn.as_mut().map(|worn| {
            let now = Rail::new(&hands[worn.hand]);
            let was = worn.was.replace(now.clone()).unwrap_or_else(|| now.clone());
            (was, now, worn.seat)
        });
        if let (Some(worn), Some((was, now, _))) = (&mut self.worn, &mut rail) {
            worn.settle(&mut self.now, &mut self.before, was, now, dt, steps);
        }
        self.feel(hands, cloth, lay, dt);
        self.held = [0.0; PEARLS];
        let air = (-h * AIR).exp();
        for z in 1..=steps as usize {
            let part = z as f64 / steps;
            for (a, b) in self.now.iter_mut().zip(&mut self.before) {
                let speed = sub(*a, *b);
                *b = *a;
                push(a, speed, air);
                a[1] -= WEIGHT * h * h;
            }
            for (p, to) in &pins {
                let k = (-(p.age + part * dt) * 26.0).exp();
                let mut at = mix(p.was, *to, part);
                push(&mut at, p.off, k);
                self.now[p.pearl] = at;
            }
            let mut touching = [Contact::default(); PEARLS];
            let finger = rail
                .as_ref()
                .map(|(was, now, seat)| Finger::new(was, now, &pearls, *seat, part, steps));
            if let Some(finger) = &finger {
                for i in 0..PEARLS {
                    finger.keep_on(&mut self.now[i], &mut self.before[i], i, self.held[i] > 0.0);
                    touching[i].ring = finger.nearest(self.now[i]);
                }
            }
            for round in 0..ROUNDS {
                thread.tighten(&mut self.now, round);
                if let Some(finger) = &finger {
                    for (p, c) in self.now.iter_mut().zip(&mut touching).enumerate() {
                        finger.push_out(p, c.0, c.1);
                    }
                }
                if round % 7 == 5 {
                    self.lie_on_cloth(&thread, &touching, part, h / dt);
                }
            }
            if let Some(finger) = &finger {
                for (i, c) in touching.iter().enumerate() {
                    self.held[i] = c.pushed;
                    finger.drag(&mut self.now[i], &mut self.before[i], c);
                }
            }
            thread.calm(&self.now, &mut self.before);
        }
        for (pinch, (_, to)) in self.pinches.iter_mut().zip(&pins) {
            pinch.was = *to;
            pinch.age += dt;
        }
    }

    /// The speeds are kept as distances of a small step, which may have another length now.
    fn match_speed(&mut self, small: f64) {
        if self.small > 0.0 && (self.small - small).abs() > 1e-7 {
            let k = small / self.small;
            for (a, b) in self.now.iter().zip(&mut self.before) {
                *b = mix(*a, *b, k);
            }
        }
        self.small = small;
    }

    /// Pearls do not go into the hands. `share` is the part of a frame that a small step is.
    fn lie_on_cloth(
        &mut self,
        thread: &Thread,
        touching: &[Contact; PEARLS],
        part: f64,
        share: f64,
    ) {
        for i in 0..PEARLS {
            if self.around[i].is_empty() || !thread.loose[i] || touching[i].beside {
                continue;
            }
            let Some(cloth) = self.around[i].touch(self.now[i], part) else {
                continue;
            };
            let deep = self.pearls.radii[i] - cloth.above;
            if deep <= 0.0 || deep >= 0.03 {
                continue;
            }
            let out = deep.min(0.0012);
            let n = cloth.normal;
            let mut slide = sub(self.now[i], self.before[i]);
            push(&mut slide, cloth.went, -share);
            let into = dot(slide, n);
            push(&mut self.now[i], n, out);
            push(&mut self.before[i], n, out + into.min(0.0) - into * 0.25);
            push(&mut self.before[i], slide, 0.25);
        }
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        if self.grown <= 0.02 {
            return;
        }
        for (i, &p) in self.now.iter().enumerate() {
            let at = narrow(p);
            let r = self.pearls.radii[i] as f32 * self.grown;
            let front = easel.towards(at);
            let (across, up) = easel.facing(at);
            let on = |a: f32, out: f32, raised: f32| {
                let (sin, cos) = a.sin_cos();
                at + front * raised + across * (cos * out) + up * (sin * out)
            };
            easel.body = Body::Socket;
            easel.fan(
                at + front * (r * 0.25),
                &round(14, |a| on(a, r, r * 0.25)),
                Tone::Paper,
            );
            easel.outline(&round(14, |a| on(a, r, r * 0.25 + 0.0006)), pen(0.72));
            if r * easel.camera.px_per_metre > 5.0 {
                let shade = trace(5, |t| on(-1.35 + 1.44 * t, r * 0.58, r * 0.25 + 0.0008));
                easel.line(&shade, pen(0.55).grey().tapers());
            }
        }
    }
}

fn small_steps(dt: f64) -> f64 {
    (dt * STEPS - 0.01).ceil().max(1.0)
}

impl Worn {
    /// At first the necklace goes with the hand, and when it is let go it has the hand's speed.
    fn settle(
        &mut self,
        now: &mut [Point],
        before: &mut [Point],
        was: &mut Rail,
        rail: &Rail,
        dt: f64,
        steps: f64,
    ) {
        if self.age >= self.settles {
            return;
        }
        let went = sub(rail.middle[self.seat], was.middle[self.seat]);
        let free = self.age + dt >= self.settles;
        self.age += dt;
        for (a, b) in now.iter_mut().zip(before) {
            if free {
                push(b, went, -1.0 / steps);
            } else {
                push(a, went, 1.0);
                push(b, went, 1.0);
            }
        }
        if !free {
            *was = rail.clone();
        }
    }

    /// On which side of the finger the weight of the pearls is, and how fast it goes round.
    fn measure(&mut self, pearls: &[Point], sizes: &Pearls, hand: &Hand, dt: f64) {
        let rail = match &self.was {
            Some(rail) => rail.clone(),
            None => Rail::new(hand),
        };
        let mut middle = [0.0; 3];
        let mut weight = 0.0;
        for (i, &p) in pearls.iter().enumerate() {
            let w = sizes.weight(i);
            push(&mut middle, p, w);
            weight += w;
        }
        let middle = middle.map(|v| v / weight);
        let far = |k: usize| len(sub(rail.middle[k], pearls[0]));
        let ring = (1..Rail::RINGS).fold(0, |best, k| if far(k) < far(best) { k } else { best });
        let ahead = rail.ahead[ring];
        let down = [
            ahead[1] * ahead[0],
            ahead[1] * ahead[1] - 1.0,
            ahead[1] * ahead[2],
        ];
        let down = down.map(|v| v / len(down).max(1e-9));
        let across = [
            ahead[1] * down[2] - ahead[2] * down[1],
            ahead[2] * down[0] - ahead[0] * down[2],
            ahead[0] * down[1] - ahead[1] * down[0],
        ];
        let out = sub(middle, rail.middle[ring]);
        let (x, y) = (dot(out, down), dot(out, across));
        let mut turned = y.atan2(x) - self.angle;
        turned -= (turned / TAU).round() * TAU;
        self.angle += turned;
        self.speed += (turned / dt - self.speed) * (1.0 - (-dt * 24.0).exp());
        self.reach = x.hypot(y);
        self.down = down;
        self.across = across;
        self.ahead = ahead;
    }
}

/// The finger in one small step.
struct Finger<'a> {
    now: &'a Rail,
    pearls: &'a Pearls,
    seat: usize,
    middle: [Point; Rail::RINGS],
    /// How far each ring goes in a small step.
    went: [Point; Rail::RINGS],
    /// How far from the first ring the hand begins, and from the seat the fingertip.
    hand_at: f64,
    tip_at: f64,
}

impl<'a> Finger<'a> {
    fn new(
        was: &Rail,
        now: &'a Rail,
        pearls: &'a Pearls,
        seat: usize,
        part: f64,
        steps: f64,
    ) -> Self {
        let last = &now.middle;
        Self {
            now,
            pearls,
            seat,
            middle: from_fn(|k| mix(was.middle[k], last[k], part)),
            went: from_fn(|k| sub(last[k], was.middle[k]).map(|v| v / steps)),
            hand_at: len(sub(last[2], last[0])),
            tip_at: len(sub(last[Rail::RINGS - 2], last[seat])),
        }
    }

    /// Behind the finger is the hand, which nothing goes back over. What lies on the finger slides
    /// into the fold of its joint little by little, and never off its end.
    fn keep_on(&self, p: &mut Point, before: &mut Point, i: usize, held: bool) {
        let (ahead, r) = (self.now.ahead[0], self.pearls.radii[i]);
        let away = sub(*p, self.middle[0]);
        let along = dot(away, ahead);
        let beside = dot(away, away) - along * along;
        let stop = self.hand_at;
        if along < stop + r && along > stop - 0.03 && beside < 0.002_025 {
            let out = (stop + r - along).min(0.0006);
            let into = dot(sub(sub(*p, *before), self.went[0]), ahead).min(0.0);
            push(p, ahead, out - into);
            push(before, ahead, out);
        }
        if held {
            let ahead = self.now.ahead[self.seat];
            let along = dot(sub(*p, self.middle[self.seat]), ahead);
            let back = (along - self.tip_at).clamp(0.0, 0.0006);
            let by = (-along * 0.03).clamp(-0.00025, 0.00025) - back;
            push(p, ahead, by);
            push(before, ahead, by);
        }
    }

    /// The ring next to a pearl, or none when it is far from the finger.
    fn nearest(&self, p: Point) -> Option<usize> {
        let mut nearest = 0.0016;
        let mut ring = None;
        for (k, &m) in self.middle.iter().enumerate() {
            let away = sub(p, m);
            let far = dot(away, away);
            if far < nearest {
                nearest = far;
                ring = Some(k);
            }
        }
        ring
    }

    fn push_out(&self, i: usize, p: &mut Point, c: &mut Contact) {
        const BESIDE: f64 = 0.005;
        let Some(k) = c.ring else {
            return;
        };
        let mut out = sub(*p, self.middle[k]);
        let along = dot(out, self.now.ahead[k]);
        push(&mut out, self.now.ahead[k], -along);
        let far = len(out).max(1e-9);
        if far > self.now.thickest + BESIDE + self.pearls.radii[i] {
            c.beside = false;
            return;
        }
        let touches = self.now.thickness(k, out) + self.pearls.radii[i];
        c.beside = far < touches + BESIDE;
        if far < touches {
            c.normal = out.map(|v| v / far);
            c.pushed += touches - far;
            push(p, c.normal, touches - far);
        }
    }

    /// The cloth takes the pearls along. It bites along the finger and lets them slip round it.
    fn drag(&self, p: &mut Point, before: &mut Point, c: &Contact) {
        let Some(k) = c.ring.filter(|_| c.pushed > 0.0) else {
            return;
        };
        let ahead = self.now.ahead[k];
        let slide = sub(sub(*p, *before), self.went[k]);
        let (along, out) = (dot(slide, ahead), dot(slide, c.normal));
        let mut round = slide;
        push(&mut round, ahead, -along);
        push(&mut round, c.normal, -out);
        let grip = c.pushed * GRIP;
        let far = len(round);
        let slip = if far > 0.0 {
            (c.pushed * SLIP / far).min(1.0)
        } else {
            0.0
        };
        push(p, ahead, -along.clamp(-grip, grip));
        push(p, round, -slip);
        push(before, c.normal, out.clamp(0.0, c.pushed));
    }
}

/// The thread and what it holds on to.
struct Thread {
    pearls: Pearls,
    /// How easily each pearl is moved: 1 for the smallest, 0 for one that is held.
    light: [f64; PEARLS],
    /// Pearls that are not between fingers.
    loose: [bool; PEARLS],
}

impl Thread {
    fn new(pearls: Pearls, pins: &[(Pinch, Point)]) -> Self {
        let mut out = Self {
            pearls,
            light: from_fn(|i| 1.0 / pearls.weight(i)),
            loose: [true; PEARLS],
        };
        for (p, _) in pins {
            out.light[p.pearl] = 0.0;
            for near in [PEARLS - 1, 0, 1] {
                out.loose[(p.pearl + near) % PEARLS] = false;
            }
        }
        out
    }

    /// Two pearls are `far` from each other, or at least so far.
    fn pull(&self, x: &mut [Point], [i, j]: [usize; 2], far: f64, at_least: bool) {
        let d = sub(x[j], x[i]);
        let square = dot(d, d);
        if at_least && square >= far * far {
            return;
        }
        let share = self.light[i] + self.light[j];
        if share == 0.0 {
            return;
        }
        let length = square.sqrt().max(1e-9);
        let k = (length - far) / length / share;
        push(&mut x[i], d, k * self.light[i]);
        push(&mut x[j], d, -k * self.light[j]);
    }

    fn tighten(&self, x: &mut [Point], round: usize) {
        for q in 0..PEARLS {
            let i = if round % 2 == 1 { PEARLS - 1 - q } else { q };
            self.pull(x, [i, (i + 1) % PEARLS], self.pearls.gaps[i], false);
        }
        if round.is_multiple_of(2) {
            // It bends only so far.
            for i in (0..PEARLS).filter(|&i| self.light[i] > 0.0) {
                let before = (i + PEARLS - 1) % PEARLS;
                let far = (self.pearls.gaps[before] + self.pearls.gaps[i]) * 0.93;
                self.pull(x, [before, (i + 1) % PEARLS], far, true);
            }
        }
        if round % 7 == 3 {
            for i in 0..PEARLS {
                for j in i + 2..PEARLS {
                    if j - i < PEARLS - 1 {
                        self.pull(x, [i, j], self.pearls.radii[i] + self.pearls.radii[j], true);
                    }
                }
            }
        }
    }

    /// Takes away the speed with which neighbours part and the one with which the thread bends.
    fn calm(&self, x: &[Point], before: &mut [Point]) {
        for round in 0..6 {
            for q in 0..PEARLS {
                let i = if round % 2 == 1 { PEARLS - 1 - q } else { q };
                let j = (i + 1) % PEARLS;
                let share = self.light[i] + self.light[j];
                if share == 0.0 {
                    continue;
                }
                let d = sub(x[j], x[i]);
                let parts = sub(sub(x[j], before[j]), sub(x[i], before[i]));
                let k = dot(parts, d) / dot(d, d).max(1e-12) / share;
                push(&mut before[i], d, -k * self.light[i]);
                push(&mut before[j], d, k * self.light[j]);
            }
        }
        for i in 0..PEARLS {
            let (a, b) = ((i + PEARLS - 1) % PEARLS, (i + 1) % PEARLS);
            let light = [a, i, b].map(|k| self.light[k]);
            if light.contains(&0.0) {
                continue;
            }
            let share = STIFF / (light[0] + 4.0 * light[1] + light[2]);
            let speed = |k: usize| sub(x[k], before[k]);
            let mut bends = speed(a);
            push(&mut bends, speed(i), -2.0);
            push(&mut bends, speed(b), 1.0);
            push(&mut before[a], bends, share * light[0]);
            push(&mut before[i], bends, -2.0 * share * light[1]);
            push(&mut before[b], bends, share * light[2]);
        }
    }
}
