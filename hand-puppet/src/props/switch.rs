//! An old switch on the wall. The finger pushes the lever, and past the middle its spring throws it
//! to the other side.

use super::easel::{Easel, Tone, middle, pen, round, round_corners};
use super::sizes::FixedSize;
use super::{Wall, grow};
use crate::finger::IndexFinger;
use crate::hand::Hand;
use crate::math::{Vec3, vec3};
use crate::raster::Body;

const YAW: f32 = 0.70;
/// How far the lever leans at each end, in radians, and how long it is, in millimetres.
const LEANS: f32 = 0.47;
const LEVER: f32 = 28.5;
const LEVER_RADIUS: f32 = 5.5;
const UP: Vec3 = vec3(0.0, 1.0, 0.0);

/// The lever from the plate to its end: distances and radii.
const SHAPE: [[f32; 2]; 8] = [
    [0.0, 3.8],
    [28.0, 6.0],
    [30.0, 5.86],
    [31.6, 5.3],
    [32.9, 4.4],
    [33.8, 3.1],
    [34.3, 1.7],
    [34.5, 0.15],
];

/// Where the switch is, which way it faces and how large it is.
#[derive(Clone, Copy, Debug)]
pub struct Plate {
    pub at: Vec3,
    pub out: Vec3,
    /// The metres of a millimetre.
    pub scale: f32,
}

#[derive(Debug)]
pub struct Switch {
    size: &'static FixedSize,
    pub shown: bool,
    /// The switch turns the light on and off.
    pub wired: bool,
    /// The way a finger pushes the lever: 1 is up, -1 down and 0 neither.
    pub push: f32,
    hand: usize,
    side: f32,
    grown: f32,
    up: bool,
    lean: f32,
    speed: f32,
}

impl Switch {
    pub(super) fn new(size: &'static FixedSize) -> Self {
        Self {
            size,
            shown: false,
            wired: false,
            push: 0.0,
            hand: 0,
            side: 1.0,
            grown: 0.0,
            up: true,
            lean: LEANS,
            speed: 0.0,
        }
    }

    /// The switch is up, for `hand`, which is drawn with `mirror`.
    pub fn prepare(&mut self, hand: usize, mirror: f32) {
        self.hand = hand;
        self.side = mirror;
        self.push = 0.0;
        self.up = true;
    }

    pub fn plate(&self) -> Plate {
        let place = self.size.at;
        Plate {
            at: vec3(place.x * self.side, place.y, place.z),
            out: vec3(-self.side * YAW.cos(), 0.0, YAW.sin()),
            scale: self.size.scale,
        }
    }

    /// A point so many millimetres out of the wall, up and across.
    fn at(&self, [out, up, across]: [f32; 3], grown: f32) -> Vec3 {
        let plate = self.plate();
        let k = plate.scale * grown;
        plate.at + plate.out * (out * k) + UP * (up * k) + UP.cross(plate.out) * (across * k)
    }

    pub(super) fn put_down(&mut self) {
        self.shown = false;
        self.push = 0.0;
        self.wired = false;
    }

    /// Says when the lever has gone over: `true` when it is up now.
    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) -> Option<bool> {
        const FARTHEST: f32 = LEANS * 1.05;
        grow(&mut self.grown, self.shown, dt, 16.0, 20.0);
        if self.grown <= 0.03 && !self.shown {
            self.up = true;
            self.lean = LEANS;
            self.speed = 0.0;
            return None;
        }
        let push = self.push;
        let stop = (push != 0.0).then(|| self.finger_at(&hands[self.hand], push));
        let steps = (dt * 480.0).ceil().max(1.0);
        let h = dt / steps;
        let mut flipped = None;
        for _ in 0..steps as usize {
            let rest = if self.up { LEANS } else { -LEANS };
            self.speed += (7600.0 * (rest - self.lean) - 84.0 * self.speed) * h;
            self.lean += self.speed * h;
            if self.lean.abs() > FARTHEST {
                self.lean = FARTHEST.copysign(self.lean);
                self.speed *= -0.25;
            }
            let Some(stop) = stop else {
                continue;
            };
            if (push < 0.0 && self.lean > stop) || (push > 0.0 && self.lean < stop) {
                self.lean = stop.clamp(-FARTHEST, FARTHEST);
                self.speed = 0.0;
            }
            if (push < 0.0) == self.up && self.lean * push > 0.06 {
                self.up = !self.up;
                self.speed = push * 14.0;
                flipped = Some(self.up);
            }
        }
        flipped.filter(|_| self.wired)
    }

    /// How far the finger that pushes up or down lets the lever lean.
    fn finger_at(&self, hand: &Hand, push: f32) -> f32 {
        let plate = self.plate();
        let foot = self.at([2.0, 0.0, 0.0], 1.0);
        let across = UP.cross(plate.out);
        let long = LEVER * plate.scale;
        let mut stop = -9.0 * push;
        let finger = IndexFinger::new(hand);
        for (section, d) in finger.pushing() {
            let q = section.at - foot;
            let (out, up, aside) = (q.dot(plate.out), q.y, q.dot(across));
            let radius = finger.towards(&section, d, UP * push) + LEVER_RADIUS * plate.scale;
            if out < 0.002 || aside.abs() >= radius {
                continue;
            }
            let r = (radius * radius - aside * aside).sqrt();
            let far = out.hypot(up);
            if far >= long + r {
                continue;
            }
            let beside = if (far * far - r * r).max(0.0).sqrt() <= long {
                (r / far).min(1.0).asin()
            } else {
                let cos = (long * long + far * far - r * r) / (2.0 * long * far);
                cos.clamp(-1.0, 1.0).acos()
            };
            let lean = up.atan2(out) + beside * push;
            stop = if push < 0.0 {
                stop.min(lean)
            } else {
                stop.max(lean)
            };
        }
        stop
    }

    pub(super) fn is_solid(&self) -> bool {
        self.grown > 0.5
    }

    /// The plate as something that nothing goes into.
    pub(super) fn wall(&self, at: Vec3) -> Option<Wall> {
        if !self.is_solid() {
            return None;
        }
        let plate = self.plate();
        let q = (at - plate.at) * (1.0 / plate.scale);
        let own = [q.dot(UP.cross(plate.out)), q.dot(plate.out), q.y];
        Wall::of_box(own, [31.0, 5.0, 50.0], plate.scale, plate.out)
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        const RAISED: f32 = 0.0009;
        if self.grown <= 0.03 {
            return;
        }
        let grown = self.grown;
        let plate = self.plate();
        let at = |p: [f32; 3]| self.at(p, grown);
        let sheet = |w: f32, h: f32, r: f32, steps: usize, out: f32| -> Vec<Vec3> {
            round_corners(w, h, r, steps)
                .into_iter()
                .map(|[across, up]| at([out, up, across]))
                .collect()
        };
        let back = sheet(31.0, 50.0, 7.0, 7, 0.0);
        let edge = sheet(31.0, 50.0, 7.0, 7, 1.8);
        let front = sheet(27.4, 46.4, 5.0, 7, 5.0);
        let slot = sheet(7.4, 15.5, 4.4, 4, 5.1);
        let sheets = [back, edge, front];
        easel.body = Body::Rim;
        easel.heap(&sheets, Tone::Paper);
        easel.body = Body::Plate;
        easel.fan(middle(&slot), &slot, Tone::Ink);
        let lever = self.lever();
        easel.body = Body::White;
        easel.heap(&lever, Tone::Ink);

        let [back, edge, front] = &sheets;
        easel.outline(&easel.all_raised(back, RAISED), pen(1.05));
        easel.outline(&easel.all_raised(edge, 0.0004), pen(0.75));
        if plate.out.dot(easel.towards(plate.at)) <= 0.0 {
            return;
        }
        easel.outline(&easel.all_raised(front, RAISED), pen(0.55));
        easel.outline(&easel.all_raised(&slot, RAISED), pen(0.55));
        for (high, turn) in [(38.0, -0.35_f32), (-38.0, 0.5)] {
            let screw = round(18, |a| at([5.4, high + a.sin() * 4.2, a.cos() * 4.2]));
            easel.outline(&easel.all_raised(&screw, RAISED), pen(0.6));
            let (sin, cos) = turn.sin_cos();
            let cut =
                [-1.0, -0.5, 0.0, 0.5, 1.0].map(|u| at([5.6, high + sin * 3.4 * u, cos * 3.4 * u]));
            easel.line(&easel.all_raised(&cut, 0.0012), pen(0.8));
        }
        let hull = easel.hull(lever.into_iter().flatten());
        easel.outline(&easel.all_raised(&hull, 0.0005), pen(0.45));
        self.draw_shine(easel);
    }

    fn lever_way(&self) -> Vec3 {
        let (sin, cos) = self.lean.sin_cos();
        self.plate().out * cos + UP * sin
    }

    fn lever(&self) -> Vec<Vec<Vec3>> {
        let out = self.plate().out;
        let (sin, cos) = self.lean.sin_cos();
        let (way, up, across) = (self.lever_way(), out * -sin + UP * cos, UP.cross(out));
        let foot = self.at([2.0, 0.0, 0.0], self.grown);
        let k = self.size.scale * self.grown;
        SHAPE
            .iter()
            .map(|&[u, r]| {
                round(28, |a| {
                    let (sin, cos) = a.sin_cos();
                    foot + way * (u * k) + up * (cos * r * k) + across * (sin * r * k)
                })
            })
            .collect()
    }

    /// A white line along the top of the lever.
    fn draw_shine(&self, easel: &mut Easel) {
        let way = self.lever_way();
        let foot = self.at([2.0, 0.0, 0.0], self.grown);
        let k = self.size.scale * self.grown;
        let shine = [
            [13.0, 3.6],
            [17.0, 4.0],
            [21.0, 4.7],
            [25.0, 5.2],
            [28.0, 5.4],
        ]
        .map(|[u, r]| {
            let at = foot + way * (u * k);
            let front = easel.towards(at);
            let across = way.cross(front).unit();
            let near = across.cross(way);
            let above = if across.y < 0.0 { -1.0 } else { 1.0 };
            at + across * (0.52 * above * r * k) + near * (0.86 * r * k) + front * 0.0008
        });
        easel.line(&shine, pen(0.75).paper().tapers());
    }
}
