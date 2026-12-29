//! Things thrown on a wheel with a handle on them: a cup of tea and a jug of flowers.

use std::f32::consts::{PI, TAU};

use super::easel::{Easel, Tone, middle, pen, spline, trace};
use super::flower::Blossom;
use super::sizes::{FlowerSize, VesselSize};
use super::{Lag, grow};
use crate::hand::{Hand, INDEX, posed};
use crate::math::{Vec3, smoothstep, vec3};
use crate::raster::Body;
use crate::rig::{Bones, Rig};
use crate::touch::{between, last_finger, ring};

/// What a vessel looks like from the side, in millimetres: heights and radii.
struct Profile {
    foot: Vec<[f32; 2]>,
    bowl: Vec<[f32; 2]>,
    /// The middle of the handle: how far it is from the wall and how high.
    handle: Vec<[f32; 2]>,
    /// How much farther out the handle is than it was drawn.
    handle_out: f32,
    /// How thick the handle and the wall are.
    rod: f32,
    wall: f32,
    /// How high the rim is, its radius and the radius of the body at the handle.
    top: f32,
    rim: f32,
    base: f32,
    /// The lowest that what is in it can be.
    low: f32,
    /// How far a grey line runs under the rim.
    trim: f32,
    /// The height that is as far from the eye as the whole is thought to be.
    middle: f32,
    /// How many points go round it.
    around: usize,
    spout: Option<Spout>,
}

/// A jug has a spout, and what is in it stays flat and deep down.
struct Spout {
    out: f32,
    /// How far under the rim it begins.
    neck: f32,
    filled: f32,
}

fn cup(size: &VesselSize) -> Profile {
    let bowl = [
        [4.6, 20.0],
        [7.0, 25.6],
        [13.0, 32.6],
        [22.0, 37.8],
        [33.0, 41.0],
        [43.0, 43.2],
        [51.0, 46.4],
    ];
    let handle = [
        [-9.0, 35.0],
        [-3.0, 40.5],
        [3.0, 47.0],
        [10.5, 51.2],
        [18.5, 50.0],
        [24.0, 44.8],
        [25.4, 38.6],
        [23.2, 32.6],
        [18.4, 28.0],
        [12.6, 24.0],
        [7.4, 18.8],
        [1.5, 14.6],
        [-6.0, 12.8],
        [-20.0, 12.4],
    ];
    Profile {
        foot: vec![[0.0, 20.5], [1.6, 19.6], [4.6, 19.0]],
        bowl: spline(&bowl, 8),
        handle: spline(&handle, 6),
        handle_out: size.handle_out,
        rod: size.rod,
        wall: size.wall,
        top: 51.0,
        rim: 46.4,
        base: 43.0,
        low: 7.0,
        trim: 7.0,
        middle: 30.0,
        around: 64,
        spout: None,
    }
}

fn jug(size: &VesselSize) -> Profile {
    let bowl = [
        [6.0, 24.6],
        [11.0, 31.5],
        [23.0, 39.0],
        [40.0, 42.4],
        [57.0, 40.4],
        [73.0, 33.6],
        [87.0, 26.6],
        [99.0, 23.0],
        [109.0, 23.0],
        [118.0, 26.4],
        [124.0, 30.6],
    ];
    let handle = [
        [-27.0, 105.0],
        [-17.0, 112.5],
        [0.0, 117.5],
        [17.0, 112.0],
        [25.0, 94.0],
        [25.5, 70.0],
        [20.0, 46.0],
        [8.0, 31.5],
        [-6.0, 27.0],
        [-18.0, 27.0],
    ];
    Profile {
        foot: vec![[0.0, 26.0], [2.0, 24.6], [6.0, 23.6]],
        bowl: spline(&bowl, 5),
        handle: spline(&handle, 5),
        handle_out: size.handle_out,
        rod: size.rod,
        wall: size.wall,
        top: 124.0,
        rim: 30.6,
        base: 42.0,
        low: 92.0,
        trim: 21.0,
        middle: 62.0,
        around: 48,
        spout: Some(Spout {
            out: 8.5,
            neck: 26.0,
            filled: 113.0,
        }),
    }
}

impl Profile {
    /// How far from the middle and how high the handle is held.
    fn held(&self, [out, high]: [f32; 2]) -> [f32; 2] {
        [self.base + out * self.handle_out, high]
    }

    /// The radius of the body at a height.
    fn radius(&self, high: f32) -> f32 {
        let last = self.bowl.len() - 1;
        let i = (1..last).find(|&i| self.bowl[i][0] >= high).unwrap_or(last);
        let ([h0, r0], [h1, r1]) = (self.bowl[i - 1], self.bowl[i]);
        r0 + (r1 - r0) * (high - h0) / (h1 - h0)
    }
}

/// How a hand holds a vessel: which way is up and which way the handle points, seen from the palm.
#[derive(Clone, Copy, Debug)]
struct Hold {
    up: Vec3,
    handle: Vec3,
    /// Up when the hand is where it is meant to be, in the world.
    upright: Vec3,
}

impl Hold {
    /// The vessel leans towards the eye and turns its handle to the hand, both in radians.
    fn new(bones: &Bones, lean: f32, turn: f32) -> Self {
        let upright = vec3(0.0, lean.cos(), lean.sin());
        let aside = vec3(-turn.cos(), 0.0, turn.sin());
        let handle = (aside - upright * aside.dot(upright)).unit();
        Self {
            up: bones[0].components(upright),
            handle: bones[0].components(handle),
            upright,
        }
    }
}

/// Where a vessel is.
#[derive(Clone, Copy, Debug)]
struct Place {
    foot: Vec3,
    up: Vec3,
    handle: Vec3,
    /// The metres of a millimetre.
    scale: f32,
}

impl Place {
    /// `held` is the point of the hand that is at the handle, `[aside, high]` millimetres from the
    /// foot of the vessel.
    fn new(hold: &Hold, hand: &Hand, held: Vec3, [aside, high]: [f32; 2], scale: f32) -> Self {
        let side = hand.mirror();
        let palm = &hand.bones[0];
        let up = palm.turn(hold.up).sided(side);
        let handle = palm.turn(hold.handle).sided(side);
        Self {
            foot: held.sided(side) - handle * (aside * scale) - up * (high * scale),
            up,
            handle,
            scale,
        }
    }
}

/// The two edges of the body at a height, as angles round it.
#[derive(Clone, Copy, Debug)]
struct Edge {
    high: f32,
    radius: f32,
    /// Half the angle that is seen.
    half: f32,
    left: f32,
    right: f32,
}

struct Rod {
    at: Vec3,
    across: Vec3,
    raised: f32,
}

/// A vessel as it is seen in one frame.
struct Seen<'a> {
    profile: &'a Profile,
    place: Place,
    /// The third axis; it points to the eye.
    front: Vec3,
    middle: Vec3,
    to_eye: Vec3,
    eye: Vec3,
    foot: Vec<Edge>,
    bowl: Vec<Edge>,
    rim: Vec<Vec3>,
    lip: Vec<Vec3>,
    /// The edge of what is in it, and the part of it that is seen over the rim.
    level: Vec<Vec3>,
    back: Vec<Vec3>,
    handle: Vec<Rod>,
}

impl<'a> Seen<'a> {
    /// `level` is the plane of what is in it: a point and the way up.
    fn new(easel: &Easel, profile: &'a Profile, place: Place, level: (Vec3, Vec3)) -> Self {
        let middle = place.foot + place.up * (profile.middle * place.scale);
        let to_eye = easel.towards(middle);
        let front = place.up.cross(place.handle).unit();
        let front = if front.dot(to_eye) < 0.0 {
            -front
        } else {
            front
        };
        let mut out = Self {
            profile,
            place,
            front,
            middle,
            to_eye,
            eye: easel.camera.eye,
            foot: Vec::new(),
            bowl: Vec::new(),
            rim: Vec::new(),
            lip: Vec::new(),
            level: Vec::new(),
            back: Vec::new(),
            handle: Vec::new(),
        };
        out.foot = out.edges(&profile.foot);
        out.bowl = out.edges(&profile.bowl);
        let inside = front * (profile.wall * place.scale * 0.95);
        out.rim = out.turned(profile.top, profile.rim);
        out.lip = out.turned(profile.top, profile.rim - profile.wall);
        out.lip.iter_mut().for_each(|p| *p += inside);
        out.level = out.fill(level);
        out.back = out.far_side();
        out.handle = out.rods();
        out
    }

    /// The point at a height, a radius and an angle from the handle to the eye.
    fn at(&self, high: f32, radius: f32, angle: f32) -> Vec3 {
        let (mut high, mut radius) = (high, radius);
        if let Some(spout) = &self.profile.spout {
            let from = (angle.rem_euclid(TAU) - PI).abs();
            let top = self.profile.top;
            let out =
                spout.out * (-from * from / 0.30).exp() * smoothstep(top - spout.neck, top, high);
            radius += out;
            high += out * 0.62;
        }
        let (sin, cos) = angle.sin_cos();
        let Place {
            foot,
            up,
            handle,
            scale,
        } = self.place;
        foot + up * (high * scale)
            + handle * (cos * radius * scale)
            + self.front * (sin * radius * scale)
    }

    fn turned(&self, high: f32, radius: f32) -> Vec<Vec3> {
        let n = self.profile.around;
        (0..n)
            .map(|i| self.at(high, radius, i as f32 / n as f32 * TAU))
            .collect()
    }

    /// The point pressed towards the plane through the middle, so that ink can run along edges.
    /// What is behind something else stays behind it.
    fn flat(&self, p: Vec3, raised: f32) -> Vec3 {
        let way = (self.eye - p).unit();
        let far = (p - self.middle).dot(self.to_eye);
        p + way * ((raised - 0.85 * far) / way.dot(self.to_eye))
    }

    /// Where the surface of a turned body turns away from the eye, from its foot to its top.
    fn edges(&self, line: &[[f32; 2]]) -> Vec<Edge> {
        const STEP: f32 = 0.09;
        /// How far the surface is turned to the eye at a height; over 1 all of it is seen or none.
        #[derive(Clone, Copy)]
        struct Slope {
            high: f32,
            radius: f32,
            slope: f32,
            middle: f32,
        }
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let Place {
            foot,
            up,
            handle,
            scale,
        } = self.place;
        let slopes: Vec<Slope> = line
            .iter()
            .enumerate()
            .map(|(i, &[high, radius])| {
                let before = line[i.saturating_sub(1)];
                let after = line[(i + 1).min(line.len() - 1)];
                let way = (self.eye - (foot + up * (high * scale))).unit();
                let (x, y) = (handle.dot(way), self.front.dot(way));
                let steep = (after[1] - before[1]) / (after[0] - before[0]);
                Slope {
                    high,
                    radius,
                    slope: steep * up.dot(way) / x.hypot(y),
                    middle: y.atan2(x),
                }
            })
            .collect();
        let mut seen: Vec<Slope> = Vec::new();
        for (i, &c) in slopes.iter().enumerate() {
            if i > 0 && (slopes[i - 1].slope - 1.0) * (c.slope - 1.0) < 0.0 {
                let b = slopes[i - 1];
                let u = (1.0 - b.slope) / (c.slope - b.slope);
                seen.push(Slope {
                    high: mix(b.high, c.high, u),
                    radius: mix(b.radius, c.radius, u),
                    slope: 1.0,
                    middle: mix(b.middle, c.middle, u),
                });
            }
            if c.slope < 1.0 {
                seen.push(c);
            }
        }
        let edge = |high: f32, radius: f32, middle: f32, half: f32| Edge {
            high,
            radius,
            half,
            left: middle + half,
            right: middle - half,
        };
        let half = |s: &Slope| s.slope.clamp(-1.0, 1.0).acos();
        let mut out = Vec::new();
        for (i, a) in seen.iter().enumerate() {
            let from = half(a);
            out.push(edge(a.high, a.radius, a.middle, from));
            let Some(b) = seen.get(i + 1) else {
                break;
            };
            let to = half(b);
            let steps = ((to - from).abs() / STEP).ceil().min(12.0) as usize;
            for j in 1..steps {
                let x = mix(from, to, j as f32 / steps as f32);
                let u = (from.cos() - x.cos()) / (from.cos() - to.cos());
                out.push(edge(
                    mix(a.high, b.high, u),
                    mix(a.radius, b.radius, u),
                    mix(a.middle, b.middle, u),
                    x,
                ));
            }
        }
        if self.profile.spout.is_some() {
            // It begins where the body is narrowest, or its line would begin with a knot.
            let first = (0..out.len().saturating_sub(4))
                .find(|&i| out[i + 1].half >= out[i].half)
                .unwrap_or(out.len().saturating_sub(4));
            out.drain(..first);
        }
        out
    }

    /// The line where the plane `level` meets the inside of the wall.
    fn fill(&self, (on, up): (Vec3, Vec3)) -> Vec<Vec3> {
        let p = self.profile;
        let wall = self.front * (p.wall * self.place.scale * 0.9 / p.top);
        (0..p.around)
            .map(|i| {
                let angle = i as f32 / p.around as f32 * TAU;
                let inside = |h: f32| self.at(h, p.radius(h) - p.wall, angle);
                let (mut low, mut high) = (p.low, p.top - 1.0);
                for _ in 0..11 {
                    let h = (low + high) / 2.0;
                    if (inside(h) - on).dot(up) > 0.0 {
                        high = h;
                    } else {
                        low = h;
                    }
                }
                inside(low) + wall * low
            })
            .collect()
    }

    /// Whether the eye sees `p`, which is inside, through the opening.
    fn through_rim(&self, p: Vec3) -> bool {
        let prof = self.profile;
        let Place {
            foot,
            up,
            handle,
            scale,
        } = self.place;
        let opening = foot + up * (prof.top * scale) + self.front * (prof.wall * scale * 0.95);
        let way = p - self.eye;
        let q = self.eye + way * ((opening - self.eye).dot(up) / way.dot(up)) - opening;
        q.dot(handle).hypot(q.dot(self.front)) < (prof.rim - prof.wall) * scale
    }

    /// The part of the edge of what is in it that is seen over the near rim.
    fn far_side(&self) -> Vec<Vec3> {
        let n = self.level.len();
        let seen = |i: usize| self.through_rim(self.level[i % n]);
        let (mut from, mut to) = (n / 2, n);
        while from > n / 4 && seen(from - 1) {
            from -= 1;
        }
        while (from as f32) < n as f32 * 0.7 && !seen(from) {
            from += 1;
        }
        while to < n + n / 4 && seen(to + 1) {
            to += 1;
        }
        while to as f32 > n as f32 * 0.8 && !seen(to) {
            to -= 1;
        }
        let last = |i: usize, next: usize| {
            let (mut inside, mut outside) = (self.level[i % n], self.level[next % n]);
            for _ in 0..6 {
                let half = inside.lerp(outside, 0.5);
                if self.through_rim(half) {
                    inside = half;
                } else {
                    outside = half;
                }
            }
            inside
        };
        let mut out = vec![last(from, from + n - 1)];
        out.extend((from..=to).map(|i| self.level[i % n]));
        out.push(last(to, to + 1));
        out
    }

    fn rods(&self) -> Vec<Rod> {
        let p = self.profile;
        let Place {
            foot,
            up,
            handle,
            scale,
        } = self.place;
        let last = p.handle.len() - 1;
        p.handle
            .iter()
            .enumerate()
            .map(|(i, &[out, high])| {
                let out_there = p.base + out * if out > 0.0 { p.handle_out } else { 1.0 };
                let at = foot + handle * (out_there * scale) + up * (high * scale);
                let (a, b) = (p.handle[i.saturating_sub(1)], p.handle[(i + 1).min(last)]);
                let along = handle * (b[0] - a[0]) + up * (b[1] - a[1]);
                let across = along.cross((self.eye - at).unit()).unit();
                let u = i as f32 / last as f32;
                let joint = (1.0 - (u / 0.24).min((1.0 - u) / 0.34)).max(0.0);
                let behind = if p.spout.is_some() {
                    0.016 * smoothstep(1.0, 11.0, out)
                } else {
                    0.0
                };
                Rod {
                    at,
                    across: across * (p.rod * scale * (1.0 + 0.9 * joint)),
                    raised: -0.0040 - 0.012 * (-out / 3.0).clamp(0.0, 1.0) - behind,
                }
            })
            .collect()
    }

    fn draw(&self, easel: &mut Easel) {
        self.draw_faces(easel);
        self.draw_lines(easel);
    }

    fn draw_faces(&self, easel: &mut Easel) {
        easel.body = Body::Vessel;
        const ACROSS: usize = 14;
        let last = self.bowl.len().saturating_sub(1);
        let bowl: Vec<Edge> = self
            .bowl
            .iter()
            .enumerate()
            .filter(|(i, _)| i.is_multiple_of(4) || *i == last)
            .map(|(_, &e)| e)
            .collect();
        for edges in [&self.foot, &bowl] {
            let across = |e: &Edge| -> Vec<Vec3> {
                trace(ACROSS + 1, |u| {
                    self.flat(
                        self.at(e.high, e.radius, e.left + (e.right - e.left) * u),
                        0.0,
                    )
                })
            };
            for pair in edges.windows(2) {
                let (a, b) = (across(&pair[0]), across(&pair[1]));
                for j in 0..ACROSS {
                    easel.quad([a[j], a[j + 1], b[j + 1], b[j]], Tone::Paper);
                }
            }
        }
        let flat =
            |points: &[Vec3]| -> Vec<Vec3> { points.iter().map(|&p| self.flat(p, 0.0)).collect() };
        let (lip, level) = (flat(&self.lip), flat(&self.level));
        easel.band(&flat(&self.rim), &lip, Tone::Paper);
        easel.band(&lip, &level, Tone::Paper);
        easel.fan(self.flat(middle(&self.level), 0.0), &level, Tone::Ink);
        for pair in self.handle.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let corners = [
                self.flat(a.at - a.across, a.raised),
                self.flat(a.at + a.across, a.raised),
                self.flat(b.at + b.across, b.raised),
                self.flat(b.at - b.across, b.raised),
            ];
            easel.quad(corners, Tone::Paper);
        }
    }

    fn draw_lines(&self, easel: &mut Easel) {
        const RAISED: f32 = 0.0010;
        let up = |points: &[Vec3], by: f32| -> Vec<Vec3> {
            points.iter().map(|&p| self.flat(p, by)).collect()
        };
        let arc = |e: &Edge, from: f32, to: f32| -> Vec<Vec3> {
            trace(19, |t| {
                self.flat(self.at(e.high, e.radius, from + (to - from) * t), RAISED)
            })
        };
        for edges in [&self.foot, &self.bowl] {
            easel.line(&self.silhouette(edges, RAISED), pen(0.95));
        }
        easel.outline(&up(&self.rim, RAISED), pen(0.95));
        easel.outline(&up(&self.lip, RAISED), pen(0.5));
        easel.line(&up(&self.back, RAISED * 0.5), pen(0.6));
        let p = self.profile;
        if let Some(e) = self.bowl.iter().find(|e| e.high >= p.top - p.trim) {
            easel.line(
                &arc(e, e.left - 0.3, e.right + 0.3),
                pen(0.42).grey().tapers(),
            );
        }
        if p.spout.is_some() {
            for (from, to, inside) in [(27.0, 62.0, 0.42), (70.0, 82.0, 0.44)] {
                let shade: Vec<Vec3> = self
                    .bowl
                    .iter()
                    .filter(|e| (from..=to).contains(&e.high) && e.half > 0.4)
                    .map(|e| self.flat(self.at(e.high, e.radius, e.left - inside), RAISED))
                    .collect();
                if shade.len() > 3 {
                    easel.line(&shade, pen(0.55).grey().tapers());
                }
            }
        } else {
            let from = middle(&self.level);
            let shine: Vec<Vec3> = self.level[37..46]
                .iter()
                .map(|&q| self.flat(from.lerp(q, 0.76), RAISED))
                .collect();
            easel.line(&shine, pen(0.95).paper().tapers());
        }
        for side in [-1.0, 1.0] {
            let edge: Vec<Vec3> = self
                .handle
                .iter()
                .map(|r| self.flat(r.at + r.across * side, r.raised + 0.0008))
                .collect();
            easel.line(&edge, pen(0.95));
        }
    }

    /// Down the left edge, under the foot and up the right edge.
    fn silhouette(&self, edges: &[Edge], raised: f32) -> Vec<Vec3> {
        let Some(foot) = edges.first() else {
            return Vec::new();
        };
        let at = |e: &Edge, angle: f32| self.flat(self.at(e.high, e.radius, angle), raised);
        let mut out: Vec<Vec3> = edges.iter().rev().map(|e| at(e, e.left)).collect();
        let opens = foot.half > 0.02;
        if opens {
            let under = |t: f32| at(foot, foot.left + (foot.right - foot.left) * t);
            out.extend((1..18).map(|i| under(i as f32 / 18.0)));
        }
        let skip = if opens { 0 } else { 1 };
        out.extend(edges.iter().skip(skip).map(|e| at(e, e.right)));
        // Points that are almost the same would turn the line about.
        (0..out.len())
            .filter(|&i| i == 0 || (out[i] - out[i - 1]).len() > 0.0004)
            .map(|i| out[i])
            .collect()
    }
}

/// A cup of tea on the thumb and the index finger.
pub struct Tea {
    /// The metres of a millimetre when it is there.
    scale: f32,
    pub shown: bool,
    /// How full the cup is going to be.
    pub full: f32,
    level: f32,
    hand: usize,
    grown: f32,
    profile: Profile,
    hold: Hold,
    place: Option<Place>,
    slosh: Lag,
}

impl Tea {
    /// How far out and how high the fingers hold the handle, in millimetres.
    const HELD: [f32; 2] = [24.4, 40.0];
    const FULL: f32 = 0.8;

    pub(super) fn new(rig: &Rig, size: &VesselSize) -> Self {
        let style = rig.style();
        let bones = posed(rig, &style.shapes().hold_cup, &style.arms().hold_cup);
        Self {
            scale: size.scale,
            shown: false,
            full: Self::FULL,
            level: Self::FULL,
            hand: 0,
            grown: 0.0,
            profile: cup(size),
            hold: Hold::new(&bones, 0.40, 0.14),
            place: None,
            slosh: Lag::default(),
        }
    }

    pub fn take(&mut self, hand: usize) {
        self.hand = hand;
        self.shown = true;
        self.full = Self::FULL;
        self.level = Self::FULL;
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        grow(&mut self.grown, self.shown, dt, 24.0, 30.0);
        if self.grown < 0.01 {
            self.place = None;
            return;
        }
        let hand = &hands[self.hand];
        let held = between(&hand.bones);
        let scale = self.scale * self.grown;
        let place = Place::new(&self.hold, hand, held, self.profile.held(Self::HELD), scale);
        self.level += (self.full - self.level) * (1.0 - (-dt * 6.0).exp());
        if self.place.is_none() || self.grown < 0.97 {
            self.slosh = Lag::at(place.foot);
        }
        self.slosh.follow(place.foot, 15.0, 0.16, dt);
        self.place = Some(place);
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        let Some(place) = self.place.filter(|_| self.grown > 0.03) else {
            return;
        };
        // The tea finds its level a moment later and rocks before it is flat.
        let up = (self.hold.upright - (self.slosh.now - place.foot) * 9.0).unit();
        let on = place.foot + place.up * ((9.0 + 38.0 * self.level) * place.scale);
        Seen::new(easel, &self.profile, place, (on, up)).draw(easel);
    }
}

/// A flower in the jug: where it comes out, across and towards the eye, where its head is over the
/// rim, how large it is and how slowly it follows. All lengths are millimetres.
struct Stem {
    root: [f32; 2],
    head: Vec3,
    size: f32,
    slow: f32,
}

const STEMS: [Stem; 3] = [
    Stem {
        root: [-9.0, -4.0],
        head: vec3(-30.0, 55.0, -2.0),
        size: 0.66,
        slow: 0.9,
    },
    Stem {
        root: [3.0, -6.0],
        head: vec3(4.0, 88.0, -10.0),
        size: 0.74,
        slow: 1.25,
    },
    Stem {
        root: [-2.0, 4.0],
        head: vec3(-3.0, 37.0, 16.0),
        size: 0.60,
        slow: 0.6,
    },
];

/// A jug with three flowers, held by its handle with the whole hand.
pub struct Vase {
    /// The metres of a millimetre when it is there.
    scale: f32,
    pub shown: bool,
    hand: usize,
    /// 1 where the hand is drawn as it is posed, -1 where it is mirrored.
    side: f32,
    grown: f32,
    profile: Profile,
    hold: Hold,
    place: Option<Place>,
    sway: Lag,
    blossoms: [Blossom; 3],
}

impl Vase {
    /// How far out and how high the fingers hold the handle, in millimetres.
    const HELD: [f32; 2] = [25.5, 73.0];

    pub(super) fn new(rig: &Rig, size: &VesselSize, flower: &'static FlowerSize) -> Self {
        let style = rig.style();
        let bones = posed(rig, &style.shapes().handle, &style.arms().hold_vase);
        Self {
            scale: size.scale,
            shown: false,
            hand: 0,
            side: 1.0,
            grown: 0.0,
            profile: jug(size),
            hold: Hold::new(&bones, 0.30, 0.10),
            place: None,
            sway: Lag::default(),
            blossoms: std::array::from_fn(|_| Blossom::new(flower, 1.0)),
        }
    }

    pub fn take(&mut self, hand: usize) {
        self.hand = hand;
        self.shown = true;
    }

    /// Petal `i` of flower `j` falls.
    pub fn drop_petal(&mut self, j: usize, i: usize) {
        self.blossoms[j].shed(i, vec3(self.side * 0.012, 0.0, 0.034));
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        grow(&mut self.grown, self.shown, dt, 24.0, 30.0);
        self.blossoms.iter_mut().for_each(|b| b.step(dt));
        if self.grown < 0.01 {
            self.place = None;
            for b in &mut self.blossoms {
                b.grown = 0.0;
                b.make_whole();
            }
            return;
        }
        let hand = &hands[self.hand];
        self.side = hand.mirror();
        let held =
            ring(&hand.bones, INDEX).lerp(ring(&hand.bones, last_finger(hand.bones.style)), 0.5);
        let scale = self.scale * self.grown;
        let place = Place::new(&self.hold, hand, held, self.profile.held(Self::HELD), scale);
        if self.place.is_none() || self.grown < 0.97 {
            self.sway = Lag::at(place.foot);
        }
        self.sway.follow(place.foot, 14.0, 0.17, dt);
        self.place = Some(place);
        let Place {
            foot, up, handle, ..
        } = place;
        let front = up.cross(handle).unit();
        let front = if front.z < 0.0 { -front } else { front };
        let mouth = foot + up * (self.profile.top * scale);
        let behind = self.sway.now - foot;
        let behind = behind - up * (behind.dot(up) * 0.74);
        for (b, stem) in self.blossoms.iter_mut().zip(&STEMS) {
            let [across, near] = stem.root;
            let out = mouth + handle * (across * scale) + front * (near * scale);
            let h = stem.head;
            let head = handle * (h.x * scale) + up * (h.y * scale) + front * (h.z * scale);
            b.grown = stem.size * self.grown;
            b.head = mouth + head + behind * stem.slow;
            b.root = out - up * (9.0 * scale);
            b.tail = out - up * (24.0 * scale);
            b.way = (up + (b.head - out).unit() * 0.25).unit();
        }
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        let Some(place) = self.place.filter(|_| self.grown > 0.02) else {
            for b in self.blossoms.iter().filter(|b| b.seen()) {
                b.draw(easel);
            }
            return;
        };
        let filled = self.profile.spout.as_ref().map_or(0.0, |s| s.filled);
        let on = place.foot + place.up * (filled * place.scale);
        let seen = Seen::new(easel, &self.profile, place, (on, place.up));
        seen.draw(easel);
        for b in &self.blossoms {
            // The jug has been pressed flat, and the stalks go into it.
            let mut b = b.clone();
            b.root = seen.flat(b.root, 0.0);
            b.tail = seen.flat(b.tail, 0.0);
            b.draw(easel);
        }
    }
}
