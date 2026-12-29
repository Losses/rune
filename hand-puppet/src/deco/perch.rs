//! Where two eyes sit on a finger.
//!
//! When the finger is upright they stand on its tip. When it lies or points at the eye of the
//! picture they stand on the side that is up. When something is in the way they go back along the
//! finger, round it or aside. Where there is no room at all they get small and go away.

use std::f32::consts::{FRAC_PI_2, TAU};

use super::seat::wrap;
use super::surroundings::{Pipe, Surroundings};
use crate::cloth::Cloth;
use crate::finger::IndexFinger;
use crate::hand::{INDEX, share};
use crate::math::{Vec3, vec3};

/// How far back from the tip they can sit.
const BACK: [f32; 9] = [0.0, 0.5, 1.0, 1.6, 2.3, 3.0, 3.8, 4.7, 5.6];
/// Places round the finger.
const ROUND: usize = 10;
/// How far a prop is from the points that stand for it, in metres.
const PROP: f32 = 0.0024;
/// Half the size of an eye, in millimetres: across, up and towards the eye of the picture.
pub const HALF: [f32; 3] = [6.0, 9.4, 5.4];

/// A place to sit: how far back from the tip, 0 to 6, the angle round the finger, and how far
/// aside.
type Seat = [f32; 3];

/// One of the places that are compared.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Choice {
    back: f32,
    round: usize,
    aside: f32,
}

/// A plane that an eye does not go through: everything of it is `off` along `out`, or more.
#[derive(Clone, Copy, Debug)]
pub struct Cut {
    out: Vec3,
    off: f32,
}

impl Cut {
    /// `p` or, if that is behind the plane, the nearest point on it.
    pub fn keep(&self, p: Vec3) -> Vec3 {
        p - self.out * (self.out.dot(p) - self.off).min(0.0)
    }

    fn hides(&self, p: Vec3) -> bool {
        self.out.dot(p) < self.off
    }
}

/// Where both eyes are. The first one is on the right.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub up: Vec3,
    pub right: Vec3,
    /// Towards the eye of the picture.
    pub front: Vec3,
    pub middle: Vec3,
    pub eyes: [Vec3; 2],
    /// The way out of the finger there, how much it faces the eye of the picture and how much it
    /// goes up.
    out: Vec3,
    faces: f32,
    rises: f32,
}

/// What the eyes sit between.
pub struct Scene<'a> {
    pub hand: usize,
    pub finger: &'a IndexFinger,
    pub around: &'a Surroundings<'a>,
    pub cloth: &'a Cloth,
    /// The hands that are near.
    pub hands: &'a [usize],
    /// Points on everything that is held.
    pub dust: &'a [Vec3],
    /// The eyes on the other hand and how large they are.
    pub others: &'a [(Vec3, f32)],
    /// Where the necklace is on this finger, in millimetres from its first joint.
    pub necklace: Option<f32>,
    /// The way to the eye of the picture.
    pub front: Vec3,
    pub now: f64,
    /// How large the eyes are because of their mood.
    pub wide: f32,
}

/// A pipe that is near, and which part of the own finger it is.
struct Close {
    pipe: Pipe,
    own: Option<usize>,
}

/// A round thing in the way.
fn away(from: Vec3, p: Vec3, radius: f32) -> f32 {
    (p - from).len() - radius
}

/// What is known about a frame while places are compared.
struct Sight<'a> {
    scene: &'a Scene<'a>,
    near: Vec<Close>,
    necklace: Option<(Vec3, Vec3, f32)>,
    above: Vec3,
    k: f32,
    /// Metres to a millimetre of an eye.
    unit: f32,
}

pub struct Perch {
    choice: Choice,
    /// How long they have been there.
    rested: f32,
    /// Places that turned out to be too narrow, and until when nobody goes there.
    avoided: Vec<(Choice, f64)>,
    at: Option<(Seat, Seat)>,
    up: Option<Vec3>,
    frames: usize,
    pub sizes: [f32; 2],
    naps: bool,
    pub place: Option<Place>,
    pub cuts: [Vec<Cut>; 2],
}

impl Default for Perch {
    fn default() -> Self {
        Self {
            choice: Choice::default(),
            rested: 9.0,
            avoided: Vec::new(),
            at: None,
            up: None,
            frames: 0,
            sizes: [1.0; 2],
            naps: false,
            place: None,
            cuts: [Vec::new(), Vec::new()],
        }
    }
}

/// How large an eye is on a finger of this size.
pub fn size(k: f32) -> f32 {
    if k > 1.0 { k * 1.02 } else { k }
}

impl<'a> Sight<'a> {
    fn new(scene: &'a Scene<'a>) -> Self {
        let finger = scene.finger;
        let k = size(finger.fit.size);
        let reach = 0.055 * (k * 0.8).max(1.0);
        let tip = finger.section(finger.fit.end - 2.0).at;
        let near = scene
            .around
            .pipes
            .iter()
            .filter(|pipe| pipe.above(tip) < reach)
            .map(|&pipe| Close {
                pipe,
                own: (pipe.hand == scene.hand && pipe.finger == INDEX).then_some(pipe.part),
            })
            .collect();
        let necklace = scene.necklace.map(|d| {
            let on = |d: f32| finger.section(d.clamp(0.0, finger.fit.end)).at;
            let radius = (finger.fit.thickness(d, 0.0) + 5.5) * 0.001;
            (on(d - 5.0), on(d + 5.0), radius)
        });
        let front = scene.front;
        Self {
            near,
            necklace,
            above: (vec3(0.0, 1.0, 0.0) - front * front.y).unit(),
            k,
            unit: k * 0.001,
            scene,
        }
    }

    fn end(&self) -> f32 {
        self.scene.finger.fit.end
    }

    /// How far along the finger a place is, in millimetres.
    fn along(&self, back: f32) -> f32 {
        self.end() - (7.0 + 9.0 * (back - 1.0).max(0.0)) * self.k
    }

    /// The angle of a choice. The first one is the side of the finger that is up.
    fn angle(&self, back: f32, round: usize) -> f32 {
        let d = self.along(back).min(self.end() - 4.0);
        let section = self.scene.finger.section(d);
        section.aside.y.atan2(section.back.y) + round as f32 * TAU / ROUND as f32
    }

    fn place(&self, [back, angle, aside]: Seat, up: Option<Vec3>) -> Place {
        let (finger, front, k, unit) = (self.scene.finger, self.scene.front, self.k, self.unit);
        let wide = self.scene.wide;
        let (sin, cos) = (back.min(1.0) * FRAC_PI_2).sin_cos();
        let base = self.along(back);
        let d = (base + 7.0 * k * cos).min(self.end() - 4.0);
        let section = finger.section(d).turned(angle);
        let out = (section.ahead * cos + section.back * sin).unit();
        let faces = out.dot(front);
        let flat = out - front * faces;
        let lies = flat.len().min(1.0);
        let rises = flat.dot(self.above);
        let sideways = flat - self.above * rises;
        let up = match up {
            Some(up) => (up - front * up.dot(front)).unit(),
            None => {
                let high = rises + 0.75 + 1.3 * faces.max(0.0) + 0.9 * (1.0 - lies).powi(2);
                let high = high.max(0.72 * sideways.len() + 0.05);
                (sideways + self.above * high).unit()
            }
        };
        let right = up.cross(front);
        let half = HALF[0] * (0.5 + 0.5 * wide);
        let deep = vec3(
            half * 1.5 * out.dot(right),
            HALF[1] * wide * out.dot(up),
            HALF[2] * faces,
        )
        .len();
        let on = base + (7.0 + 0.42 * deep) * cos * k;
        let thick = finger.fit.thickness(on.min(self.end() - 6.0), angle);
        let middle = section.point(on - d, (thick + 0.47 * deep * k) * sin, 0.0)
            + right * (aside * 5.0 * unit);
        let apart = right * (5.75 * (0.5 + 0.5 * wide) * unit);
        Place {
            up,
            right,
            front,
            middle,
            eyes: [middle + apart, middle - apart],
            out,
            faces,
            rises,
        }
    }

    /// The part of the own finger that a place is on.
    fn part(&self, back: f32) -> usize {
        let d = if back < 1.0 {
            self.end()
        } else {
            self.along(back)
        };
        let p = self.scene.finger.section(d.min(self.end() - 3.0)).at;
        self.near
            .iter()
            .filter_map(|c| c.own.map(|part| ((c.pipe.nearest(p) - p).len(), part)))
            .fold((9.0, 2), |best, c| if c.0 < best.0 { c } else { best })
            .1
    }

    /// How far `p` is from what is held, the other eyes and the walls.
    fn above_things(&self, p: Vec3) -> f32 {
        let scene = self.scene;
        let dust = scene.dust.iter().map(|&q| away(q, p, PROP));
        let others = scene
            .others
            .iter()
            .map(|&(q, size)| away(q, p, 5.6 * size * self.unit));
        let wall = scene.around.props.wall(p).map(|wall| wall.above);
        dust.chain(others).chain(wall).fold(1.0, f32::min)
    }

    /// How far `p` is from everything. What it would sit on counts less.
    fn room(&self, p: Vec3, part: usize, out: Vec3) -> f32 {
        const PALM: f32 = 0.02;
        let eased = |above: f32, way: Vec3| above + 2.6 * self.unit * way.dot(out).max(0.0);
        let mut room = self.above_things(p);
        for h in 0..2 {
            if let Some((above, way)) = self.scene.around.palm(h, p).filter(|x| x.0 < PALM) {
                room = room.min(eased(above, way));
            }
        }
        for c in self.near.iter().filter(|c| c.own != Some(part)) {
            let off = p - c.pipe.nearest(p);
            let more = if c.own.is_some() { self.unit } else { 0.0 };
            room = room.min(eased(off.len() - c.pipe.radius + more, off.unit()));
        }
        if let Some((from, to, radius)) = self.necklace {
            let way = to - from;
            let t = ((p - from).dot(way) / way.dot(way).max(1e-9)).clamp(0.0, 1.0);
            let off = p - (from + way * t);
            room = room.min(eased(off.len() - radius, off.unit()));
        }
        room
    }

    /// Whether a finger or a palm is at `p`.
    fn is_hidden(&self, p: Vec3) -> bool {
        self.scene.around.above_palms(p) < 0.0 || self.near.iter().any(|c| c.pipe.above(p) < 0.0)
    }

    /// How good a place is: with room, seen from the front and with the head up. Nothing under
    /// `least` is worth to know exactly.
    fn worth(&self, seat: Seat, part: usize, least: f32) -> f32 {
        let place = self.place(seat, None);
        let [back, _, aside] = seat;
        let mut worth = -0.6 * (-place.faces - 0.25).max(0.0)
            + 0.25 * place.faces.max(0.0)
            + 0.70 * place.up.dot(self.above)
            + 0.30 * place.rises
            - 0.26 * back.min(1.0)
            - 0.07 * (back - 1.0).max(0.0)
            - 0.26 * aside.abs();
        if worth <= least {
            return worth;
        }
        for eye in place.eyes {
            for y in [-0.40, 0.45] {
                let p = eye + place.up * (y * HALF[1] * self.unit);
                let room = self.room(p, part, place.out) / self.unit;
                worth -= 0.55 * (5.2 - room).max(0.0);
            }
        }
        if worth <= least {
            return worth;
        }
        for eye in place.eyes {
            let before = |far: f32| eye + self.scene.front * (far * self.unit);
            if self.is_hidden(before(9.0)) || self.is_hidden(before(19.0)) {
                worth -= 0.70;
            }
        }
        worth
    }
}

/// A point of the cloth near an eye, seen from its middle.
#[derive(Clone, Copy)]
struct Speck {
    off: Vec3,
    far: f32,
}

/// How much room an eye has, and the planes that keep the rest out of it.
struct Fit {
    room: f32,
    cuts: Vec<Cut>,
}

impl Sight<'_> {
    /// Looks at the cloth as it is drawn round the eye `i` of `place`.
    fn fit(&self, place: &Place, i: usize, size: f32) -> Fit {
        /// The parts of a hand: five fingers and the palm.
        const PARTS: usize = 6;
        const GAP: f32 = 0.0004;
        let (scene, unit) = (self.scene, self.unit);
        let eye = place.eyes[i];
        let big = 10.5 * unit * scene.wide;
        let inward = place.right * if i == 0 { 1.0 } else { -1.0 };
        let mut cuts = vec![Cut {
            out: inward,
            off: inward.dot(place.middle) + 0.10 * unit,
        }];
        let cut = |out: Vec3, above: f32| {
            (above < big).then(|| Cut {
                out,
                off: out.dot(eye) - above + GAP,
            })
        };
        let mut room = 1.0f32;
        let mut specks = Vec::new();
        let surface = scene.cloth.surface();
        for &h in scene.hands {
            let points = scene.cloth.points(h);
            let mut nearest: [Option<(f32, usize)>; PARTS] = [None; PARTS];
            for (k, (p, &part)) in points.iter().zip(&surface.part).enumerate() {
                let part = usize::from(part);
                let off = p.at - eye;
                if off.x.abs() > big || (h == scene.hand && part == INDEX) {
                    continue;
                }
                let far = off.dot(off);
                if far >= big * big {
                    continue;
                }
                specks.push(Speck { off, far });
                if nearest[part].is_none_or(|(least, _)| far < least) {
                    nearest[part] = Some((far, k));
                }
            }
            for (far, k) in nearest.into_iter().flatten() {
                let (far, p) = (far.sqrt().max(1e-6), &points[k]);
                let off = eye - p.at;
                if off.dot(p.normal) < 0.0 {
                    cuts.extend(cut(p.normal, -far));
                    room = room.min(-far);
                } else {
                    let out = off * (1.0 / far);
                    cuts.extend(cut(out, far));
                    room = room.min(far + 2.6 * unit * out.dot(place.out).max(0.0));
                }
            }
        }
        if room > 0.0 {
            self.carve(place, eye, size, &specks, &mut cuts);
        }
        let dust = scene.dust.iter().map(|&q| ((eye - q).len(), q));
        let nearest = dust.fold((big, None), |best, (far, q)| {
            if far < best.0 { (far, Some(q)) } else { best }
        });
        if let (far, Some(q)) = nearest
            && far > 1e-5
        {
            cuts.extend(cut((eye - q) * (1.0 / far), far - PROP));
        }
        for &(q, size) in scene.others {
            let off = eye - q;
            let far = off.len().max(1e-6);
            if size > 0.1 && far < 2.0 * big {
                let out = off * (1.0 / far);
                cuts.push(Cut {
                    out,
                    off: out.dot(q) + far * 0.5 + 0.10 * unit,
                });
            }
        }
        if let Some(wall) = scene.around.props.wall(eye) {
            cuts.extend(cut(wall.out, wall.above));
        }
        let room = room.min(self.above_things(eye));
        Fit {
            room: ((room / unit + 0.6) / 4.2).clamp(0.0, 1.0),
            cuts,
        }
    }

    /// Cloth that is still inside of the eye gets another plane, the nearest first.
    fn carve(&self, place: &Place, eye: Vec3, size: f32, specks: &[Speck], cuts: &mut Vec<Cut>) {
        const TIMES: usize = 7;
        const GAP: f32 = 0.0004;
        let wide = self.scene.wide;
        let size = size.max(1e-6) * self.unit;
        let [across, up, deep] = [
            HALF[0] * (0.5 + 0.5 * wide) * size,
            HALF[1] * wide * size,
            HALF[2] * size,
        ];
        let is_inside = |off: Vec3| {
            let seen = vec3(
                off.dot(place.right) / across,
                off.dot(place.up) / up,
                off.dot(place.front) / deep,
            );
            seen.dot(seen) <= 1.0
        };
        let inside: Vec<Speck> = specks
            .iter()
            .copied()
            .filter(|s| is_inside(s.off))
            .collect();
        for _ in 0..TIMES {
            let left = inside
                .iter()
                .filter(|s| !cuts.iter().any(|cut| cut.hides(eye + s.off)))
                .min_by(|a, b| a.far.total_cmp(&b.far));
            let Some(speck) = left else {
                return;
            };
            let far = speck.far.sqrt().max(1e-6);
            let out = speck.off * (-1.0 / far);
            cuts.push(Cut {
                out,
                off: out.dot(eye) - far + GAP,
            });
        }
    }
}

impl Perch {
    pub fn step(&mut self, scene: &Scene, dt: f32) {
        let sight = Sight::new(scene);
        self.rested += dt;
        self.avoided.retain(|(_, until)| *until > scene.now);
        // Every hand looks for a place in another frame than the other one.
        self.frames += 1;
        if self.frames % 3 == scene.hand || self.place.is_none() {
            self.choose(&sight);
        }
        let Choice { back, round, aside } = self.choice;
        let to = [back, sight.angle(back, round), aside];
        let seat = self.go(to, dt);
        let own = sight.place(seat, None).up;
        let up = self.up.map_or(own, |up| {
            let stays = if up.dot(own) < -0.9 {
                0.0
            } else {
                1.0 - share(18.0, dt)
            };
            (up * stays + own * (1.0 - stays)).unit()
        });
        self.up = Some(up);
        let place = sight.place(seat, Some(up));
        let fits = [0, 1].map(|i| sight.fit(&place, i, self.sizes[i]));
        let rooms = [fits[0].room, fits[1].room];
        self.cuts = fits.map(|fit| fit.cuts);
        self.place = Some(place);
        let least = rooms[0].min(rooms[1]);
        let is_there = (seat[0] - to[0]).abs() < 0.15
            && (seat[2] - to[2]).abs() < 0.2
            && (seat[1] - to[1]).cos() > 0.95;
        if least < 0.5 && is_there {
            self.avoided.push((self.choice, scene.now + 1.2));
            self.rested = 9.0;
        }
        self.naps = least < if self.naps { 0.46 } else { 0.32 };
        for (size, room) in self.sizes.iter_mut().zip(rooms) {
            let to = if self.naps {
                0.0
            } else {
                room.min(least + 0.12)
            };
            *size += (to - *size) * share(if to < *size { 60.0 } else { 14.0 }, dt);
            *size = size.min(room + 0.2);
        }
    }

    /// Looks for a better place. One that is only a little better is not worth the way.
    fn choose(&mut self, sight: &Sight) {
        let long = sight.end();
        let now = self.choice;
        let is_avoided = |choice: Choice| self.avoided.iter().any(|(c, _)| *c == choice);
        let worth = |c: Choice, part: usize, least: f32| {
            sight.worth([c.back, sight.angle(c.back, c.round), c.aside], part, least)
        };
        let own = if sight.along(now.back) < long * 0.34 {
            -99.0
        } else if is_avoided(now) {
            -1.4
        } else {
            worth(now, sight.part(now.back), -99.0)
        };
        let mut best = own + if self.rested < 0.35 { 1.1 } else { 0.40 };
        let mut found = None;
        for back in BACK {
            if sight.along(back) < long * 0.36 {
                break;
            }
            let part = sight.part(back);
            for round in 0..if back > 0.0 { ROUND } else { 1 } {
                for aside in [0.0, 1.0, -1.0] {
                    let choice = Choice { back, round, aside };
                    if is_avoided(choice) {
                        continue;
                    }
                    let worth = worth(choice, part, best);
                    if worth > best {
                        best = worth;
                        found = Some(choice);
                    }
                }
            }
        }
        if let Some(choice) = found {
            self.choice = choice;
            self.rested = 0.0;
        }
    }

    /// Goes on to the place that was chosen.
    fn go(&mut self, to: Seat, dt: f32) -> Seat {
        const STEP: f32 = 0.010;
        const TIP: f32 = 0.05;
        let (mut at, mut speed) = self.at.unwrap_or((to, [0.0; 3]));
        if at[0] < TIP {
            at[1] = to[1];
            speed[1] = 0.0;
        }
        let mut left = dt.min(0.1);
        while left > 1e-6 {
            let h = left.min(STEP);
            left -= h;
            for i in 0..3 {
                let (off, pull, slows) = if i == 1 {
                    (wrap(to[1] - at[1]), 190.0, 26.0)
                } else {
                    (to[i] - at[i], 300.0, 33.0)
                };
                speed[i] += (pull * off - slows * speed[i]) * h;
                at[i] += speed[i] * h;
            }
            at[0] = at[0].clamp(0.0, 6.0);
            at[1] = wrap(at[1]);
        }
        self.at = Some((at, speed));
        at
    }
}
