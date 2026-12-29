//! A flower: its head is heavy and sways after the hand, and its petals come off.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::easel::{Easel, Tone, pen, round, trace};
use super::sizes::FlowerSize;
use super::{Lag, grow};
use crate::hand::{Hand, INDEX, THUMB};
use crate::math::{Vec3, vec3};
use crate::raster::Body;
use crate::touch::{between, core, last_finger, pad, ring};

const PETALS: usize = 6;
const RIM: usize = 34;
/// How long a petal falls before it is gone, in seconds.
const FALLS: f32 = 2.2;
/// Where the eye is thought to be when a hand looks for a petal.
const EYE: Vec3 = vec3(0.0, 0.0, 1.05);

/// The outline of a petal: across it and from its narrow end to its round one.
fn petal() -> impl Iterator<Item = [f32; 2]> {
    (0..RIM).map(|i| {
        let (sin, cos) = (i as f32 / RIM as f32 * TAU - FRAC_PI_2).sin_cos();
        let y = 0.5 + 0.5 * sin;
        [cos * (0.23 + 0.12 * y) * 1.12, y]
    })
}

#[derive(Clone, Copy, Debug)]
struct Falling {
    /// How long the petal is, in metres.
    long: f32,
    age: f32,
    from: Vec3,
    turn: f32,
}

impl Falling {
    fn outline(&self) -> Vec<Vec3> {
        let t = self.age;
        let long = self.long * 0.96;
        let sway = (t * 4.6).sin() * (t * 1.6).min(1.0);
        let down = -0.075 * t * t * 0.55 - 0.055 * t;
        let at = self.from + vec3(sway * 0.022, down, 0.012);
        let (sin, cos) = (self.turn + sway * 0.9).sin_cos();
        let wide = 0.55 + 0.45 * (t * 3.1).cos();
        petal()
            .map(|[w, y]| {
                let (o, q) = ((y - 0.5) * long, w * long * wide);
                at + vec3(cos * o - sin * q, sin * o + cos * q, 0.0)
            })
            .collect()
    }
}

/// The frame of a head: across, up and out of its face.
struct Face {
    across: Vec3,
    up: Vec3,
    out: Vec3,
}

/// A head with its stalk.
#[derive(Clone, Debug)]
pub(super) struct Blossom {
    size: &'static FlowerSize,
    pub grown: f32,
    /// How far it is open. It goes past 1 for a moment.
    pub open: f32,
    pub head: Vec3,
    /// Where the stalk is held, the way it leaves the hand and its lower end.
    pub root: Vec3,
    pub way: Vec3,
    pub tail: Vec3,
    gone: [bool; PETALS],
    falling: Vec<Falling>,
}

impl Blossom {
    pub fn new(size: &'static FlowerSize, open: f32) -> Self {
        Self {
            size,
            grown: 0.0,
            open,
            head: Vec3::ZERO,
            root: Vec3::ZERO,
            way: Vec3::ZERO,
            tail: Vec3::ZERO,
            gone: [false; PETALS],
            falling: Vec::new(),
        }
    }

    pub fn make_whole(&mut self) {
        self.gone = [false; PETALS];
    }

    pub fn step(&mut self, dt: f32) {
        self.falling.iter_mut().for_each(|f| f.age += dt);
        self.falling.retain(|f| f.age < FALLS);
    }

    pub fn seen(&self) -> bool {
        self.grown > 0.02 || !self.falling.is_empty()
    }

    fn face(&self, to_eye: Vec3) -> Face {
        let stalk = (self.head - self.root).unit();
        let out = (to_eye + stalk * 0.38).unit();
        let across = stalk.cross(out).unit();
        Face {
            across,
            up: out.cross(across),
            out,
        }
    }

    /// A point of petal `i`. The petals of the `front` row are the ones that come off.
    fn on_petal(&self, face: &Face, i: usize, front: bool, [w, y]: [f32; 2]) -> Vec3 {
        let step = i as f32 + if front { 0.0 } else { 0.5 };
        let (sin, cos) = ((-0.62 + step / PETALS as f32) * TAU + 0.12).sin_cos();
        let open = self.open.clamp(0.12, 1.3);
        let (long, from) = (
            self.size.petal * self.grown,
            self.size.heart * 0.55 * self.grown,
        );
        let out = from + (long - from) * y * (0.45 + 0.55 * open);
        let aside = w * long * (0.35 + 0.65 * open) * 1.02;
        let layer = if front { 0.0008 } else { -0.0030 };
        self.head
            + face.across * (cos * out - sin * aside)
            + face.up * (sin * out + cos * aside)
            + face.out * (layer + (y - 0.3) * long * (1.0 - open) * 0.7)
    }

    /// The middle of petal `i` of the front row, `y` of the way out.
    pub fn petal_at(&self, i: usize, y: f32) -> Vec3 {
        let face = self.face((EYE - self.head).unit());
        self.on_petal(&face, i, true, [0.0, y])
    }

    /// Petal `i` comes off and falls from where it is, `by` farther on.
    pub fn shed(&mut self, i: usize, by: Vec3) {
        if self.grown > 0.01 && !self.gone[i] {
            let from = self.petal_at(i, 0.5) + by;
            self.gone[i] = true;
            self.falling.push(Falling {
                long: self.size.petal,
                age: 0.0,
                from,
                turn: -1.2,
            });
        }
    }

    fn stalk(&self) -> Vec<Vec3> {
        let reach = (self.head - self.root).len() * 0.55;
        let bend = self.root + self.way * reach;
        let mut out = trace(5, |t| self.tail.lerp(self.root, t));
        out.extend((1..=12).map(|i| {
            let t = i as f32 / 12.0;
            let s = 1.0 - t;
            self.root * (s * s) + bend * (2.0 * s * t) + self.head * (t * t)
        }));
        out
    }

    pub fn draw(&self, easel: &mut Easel) {
        for f in &self.falling {
            draw_petal(easel, &f.outline());
        }
        if self.grown < 0.02 {
            return;
        }
        let stalk = self.stalk();
        easel.line(&stalk[..16], pen(self.size.stem * 1.25));
        if self.open > 0.1 {
            self.draw_leaf(easel, &stalk);
        }
        let face = self.face(easel.towards(self.head));
        for front in [false, true] {
            easel.body = if front {
                Body::FrontPetal
            } else {
                Body::BackPetal
            };
            for i in 0..PETALS {
                if front && self.gone[i] {
                    continue;
                }
                let on = |at: [f32; 2]| self.on_petal(&face, i, front, at);
                let rim: Vec<Vec3> = petal().map(on).collect();
                easel.fan(on([0.0, 0.55]), &rim, Tone::Paper);
                easel.outline(&rim, pen(0.88));
                if front {
                    let vein = [0.18, 0.3, 0.42, 0.52].map(|y| on([0.0, y]) + face.out * 0.0006);
                    easel.line(&vein, pen(0.5).tapers());
                }
            }
        }
        let heart = self.head + face.out * 0.0030;
        let r = self.size.heart * self.grown * (0.6 + 0.4 * self.open.clamp(0.0, 1.2));
        let around = |a: f32| {
            let (sin, cos) = a.sin_cos();
            face.across * cos + face.up * sin
        };
        let disc = round(RIM, |a| heart + around(a) * r);
        easel.body = Body::FlowerEye;
        easel.fan(heart + face.out * 0.0012, &disc, Tone::Ink);
        easel.outline(&disc, pen(0.9));
        let shine = trace(9, |t| {
            heart + face.out * 0.0016 + around(2.0 + 1.2 * t) * (r * 0.56)
        });
        easel.line(&shine, pen(0.75).paper().tapers());
    }

    fn draw_leaf(&self, easel: &mut Easel, stalk: &[Vec3]) {
        let from = stalk[8];
        let along = (stalk[10] - stalk[6]).unit();
        let front = easel.towards(from);
        let aside = front.cross(along).unit();
        let long = self.size.petal * 0.86 * self.grown * (self.open * 1.1).clamp(0.0, 1.1);
        let way = (aside * -0.86 + along * 0.62).unit();
        let across = front.cross(way).unit();
        let bow = |y: f32| (y * PI).sin() * 0.10;
        let rim = round(32, |a| {
            let y = 0.5 - 0.5 * a.cos();
            let wide = a.sin() * 0.21 * (1.15 - 0.5 * y);
            from + way * (y * long) + across * ((wide + bow(y)) * long) - front * 0.001
        });
        easel.body = Body::Leaf;
        easel.fan(from + way * (long * 0.5), &rim, Tone::Paper);
        easel.outline(&rim, pen(0.85));
        let vein = [0.1, 0.22, 0.34, 0.46, 0.58, 0.7, 0.8]
            .map(|y| from + way * (y * long) + across * (bow(y) * long) + front * 0.0003);
        easel.line(&vein, pen(0.6).tapers());
    }
}

fn draw_petal(easel: &mut Easel, rim: &[Vec3]) {
    easel.body = Body::LoosePetal;
    easel.fan(rim[0].lerp(rim[RIM / 2], 0.5), rim, Tone::Paper);
    easel.outline(rim, pen(0.85));
}

/// A petal between two fingers.
#[derive(Clone, Copy, Debug)]
struct Plucked {
    long: f32,
    hand: usize,
    age: f32,
    at: Vec3,
    /// The way from its end to where it was fixed: when it came off, and now.
    fixed: [f32; 2],
    way: [f32; 2],
}

impl Plucked {
    fn outline(&self) -> Vec<Vec3> {
        let long = self.long * 0.96;
        let [x, y] = flat_unit(self.way);
        petal()
            .map(|[w, v]| {
                let (o, q) = ((0.92 - v) * long, w * long);
                self.at + vec3(x * o - y * q, y * o + x * q, 0.002)
            })
            .collect()
    }
}

fn flat_unit([x, y]: [f32; 2]) -> [f32; 2] {
    let l = x.hypot(y);
    if l > 0.0 { [x / l, y / l] } else { [0.0, 0.0] }
}

/// The flower a hand holds between its thumb and its index finger.
#[derive(Debug)]
pub struct Flower {
    pub shown: bool,
    pub open: bool,
    /// What a hand that pulls at a petal moves the head by.
    pub pull: Vec3,
    hand: usize,
    /// How long the stalk is, 1 for all of it.
    tall: f32,
    opening: f32,
    blossom: Blossom,
    sway: Option<Lag>,
    plucked: Option<Plucked>,
}

impl Flower {
    pub(super) fn new(size: &'static FlowerSize) -> Self {
        Self {
            shown: false,
            open: false,
            pull: Vec3::ZERO,
            hand: 0,
            tall: 1.0,
            opening: 0.0,
            blossom: Blossom::new(size, 0.0),
            sway: None,
            plucked: None,
        }
    }

    pub fn take(&mut self, hand: usize, tall: f32) {
        self.hand = hand;
        self.tall = tall;
        self.shown = true;
        self.open = false;
    }

    /// Petal `i` falls off by itself.
    pub fn drop_petal(&mut self, i: usize) {
        self.blossom.shed(i, Vec3::ZERO);
    }

    /// Where petal `i` is taken hold of.
    pub fn petal_edge(&self, i: usize) -> Vec3 {
        self.blossom.petal_at(i, 0.88)
    }

    /// `hand` has petal `i` now.
    pub fn pluck(&mut self, i: usize, hand: usize) {
        self.pull = Vec3::ZERO;
        if self.blossom.grown <= 0.01 || self.blossom.gone[i] {
            return;
        }
        let at = self.petal_edge(i);
        let way = self.blossom.head - at;
        self.blossom.gone[i] = true;
        self.plucked = Some(Plucked {
            long: self.blossom.size.petal,
            hand,
            age: 0.0,
            at,
            fixed: [way.x, way.y],
            way: [way.x, way.y],
        });
    }

    /// The petal in the fingers of the other hand falls.
    pub fn let_go(&mut self) {
        if let Some(p) = self.plucked.take() {
            let [x, y] = flat_unit(p.way);
            self.blossom.falling.push(Falling {
                long: p.long,
                age: 0.0,
                from: p.at + vec3(x * 0.016, y * 0.016, 0.0),
                turn: (-p.way[1]).atan2(-p.way[0]),
            });
        }
    }

    pub(super) fn put_down(&mut self) {
        self.shown = false;
        self.open = false;
        self.pull = Vec3::ZERO;
        self.let_go();
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        const SPRING: f32 = 15.0;
        const DAMPING: f32 = 0.42;
        let blossom = &mut self.blossom;
        grow(&mut blossom.grown, self.shown, dt, 16.0, 24.0);
        let goal = if self.open { 1.0 } else { 0.0 };
        let force = SPRING * SPRING * (goal - blossom.open) - 2.0 * DAMPING * SPRING * self.opening;
        self.opening += force * dt;
        blossom.open += self.opening * dt;
        blossom.step(dt);
        if let Some(p) = &mut self.plucked {
            let hand = &hands[p.hand];
            let side = hand.mirror();
            let up = core(&hand.bones, INDEX).1;
            p.age += dt;
            let k = (p.age / 0.28).clamp(0.0, 1.0);
            let turned = k * k * (3.0 - 2.0 * k);
            let [x, y] = flat_unit(p.fixed);
            p.at = between(&hand.bones).sided(side);
            p.way = [
                x * (1.0 - turned) + up.x * side * turned,
                y * (1.0 - turned) + up.y * turned,
            ];
        }
        if blossom.grown < 0.01 {
            blossom.open = 0.0;
            blossom.make_whole();
            self.opening = 0.0;
            self.sway = None;
            return;
        }
        // The end of the stalk stays in the fist, so that it comes out nowhere.
        let hand = &hands[self.hand];
        let side = hand.mirror();
        let root = pad(&hand.bones, THUMB).inside;
        let low = ring(&hand.bones, last_finger(hand.bones.style));
        blossom.root = root.sided(side);
        blossom.way = (root - low).unit().sided(side);
        blossom.tail = root.lerp(low, blossom.grown.clamp(0.0, 1.0)).sided(side);
        let way = blossom.way;
        let rise = vec3(way.x, way.y, way.z * 0.25).unit();
        let reach = blossom.size.stalk * self.tall * blossom.grown;
        let to = blossom.root + rise * reach + self.pull;
        let sway = self.sway.get_or_insert_with(|| Lag::at(to));
        sway.follow(to, 17.0, 0.2, dt);
        sway.now = blossom.root + (sway.now - blossom.root).unit() * reach;
        blossom.head = sway.now;
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        if let Some(p) = &self.plucked {
            draw_petal(easel, &p.outline());
        }
        if self.blossom.seen() {
            self.blossom.draw(easel);
        }
    }
}
