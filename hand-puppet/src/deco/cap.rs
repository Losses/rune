//! A cap of six pieces of cloth with a propeller on it.
//!
//! The propeller turns because the hand carries it through the air, and its bearing slowly stops
//! it. Its stem is a spring: when the hand stops the blades go on and swing a few times. A blade
//! that hits a hand bounces back.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::mesh::{Net, Tailor, outlined};
use super::seat::{Loose, Turning, wrap};
use super::surroundings::{Own, Surroundings};
use crate::finger::IndexFinger;
use crate::hand::{RIGHT, share};
use crate::math::{Vec3, lerp, smoothstep, vec3};
use crate::props::{Dye, Tone, pen};

/// How long the stem and a blade are, in millimetres.
const STEM: f32 = 6.2;
const SPAN: f32 = 11.6;
/// Points round the cap.
const AROUND: usize = 36;
/// How far round the cap the peak goes to each side.
const PEAK: f32 = 1.28;

const LOOSE: Loose = Loose {
    pull: 110.0,
    slows: 19.0,
    slack: 0.12,
};

pub struct Cap {
    pub turning: Turning,
    propeller: Propeller,
    /// How much it is pushed together because something is in front of the finger.
    pub soft: f32,
}

/// The coordinates of a cap: up is its top, ahead the peak.
#[derive(Clone, Copy, Debug)]
struct Crown {
    foot: Vec3,
    up: Vec3,
    ahead: Vec3,
    aside: Vec3,
    /// In millimetres.
    radius: f32,
    high: f32,
}

impl Crown {
    fn new(finger: &IndexFinger, angle: f32, soft: f32) -> Self {
        let fit = finger.fit;
        let k = fit.size;
        let base = fit.end - 11.5 * k;
        let high = fit.end + 2.8 * k * (1.0 - 0.8 * soft) - base;
        let section = finger.section(base + high * 0.4);
        let (sin, cos) = (0.48 * soft - 0.22).sin_cos();
        let way = section.turned(angle).back;
        let up = (section.ahead * cos - way * sin).unit();
        Self {
            foot: section.point(-high * 0.4, 0.0, 0.0),
            up,
            ahead: (way - up * way.dot(up)).unit(),
            aside: section.ahead.cross(way),
            radius: fit.widest(base) + 1.9 * k,
            high,
        }
    }

    fn point(&self, up: f32, ahead: f32, aside: f32) -> Vec3 {
        self.foot + (self.up * up + self.ahead * ahead + self.aside * aside) * 0.001
    }

    /// The foot of the stem.
    fn top(&self, k: f32) -> Vec3 {
        self.point(self.high - 0.4 * k, -0.05 * self.radius, 0.0)
    }

    /// The point `t` of the way up the cloth at the angle `a` from the peak.
    fn cloth(&self, t: f32, a: f32, lift: f32) -> Vec3 {
        let (sin, cos) = (t * FRAC_PI_2).sin_cos();
        let up = self.high * sin.powf(0.94);
        let r = self.radius * cos.max(0.0).powf(0.70);
        let (sin, cos) = a.sin_cos();
        // The front stands a little straighter.
        let full = 1.0 + 0.07 * cos * (PI * t).sin();
        self.point(
            up + lift * 0.6 * t,
            (cos * 1.05 * full - 0.05 * t) * (r + lift),
            sin * 0.98 * (r + lift),
        )
    }

    /// A point of the peak: `t` goes out from the cap and `s` from one end of it to the other.
    fn peak(&self, t: f32, s: f32, k: f32, soft: f32) -> Vec3 {
        let r = self.radius;
        let long = 0.80 * r * (1.0 - 0.30 * soft);
        let (sin, cos) = (s * PEAK).sin_cos();
        let from = [cos * 1.05 * (r - 0.5 * k), sin * 0.98 * (r - 0.5 * k)];
        let ends = PEAK.cos() * 1.05 * r;
        let (sin, cos) = (s * FRAC_PI_2).sin_cos();
        let to = [
            ends + (1.05 * r + long - ends) * cos.max(0.0).powf(0.86),
            0.97 * r * sin.abs().powf(0.94).copysign(s),
        ];
        let (x, y) = (lerp(from[0], to[0], t), lerp(from[1], to[1], t));
        let out = (((x / 1.05).hypot(y / 0.98) - r) / long).clamp(0.0, 1.0);
        let down = 0.30 * r * (y / r).powi(2) * smoothstep(0.0, 1.0, out) + 0.12 * long * out;
        self.point(0.5 * k - down, x, y)
    }
}

/// The angle at which the peak looks past the eye and has room. `now` is where it is.
fn peak_angle(finger: &IndexFinger, around: &Surroundings, hand: usize, now: Option<f32>) -> f32 {
    /// How far it looks past the eye, and the side of the thumb.
    const PAST: f32 = 0.72;
    const THUMB: f32 = 1.4;
    let fit = finger.fit;
    let k = fit.size;
    let base = finger.section(fit.end - 10.0 * k);
    let (x, y) = (base.back.z, base.aside.z);
    let to_eye = y.atan2(x);
    let wanted = if x.hypot(y) < 0.15 {
        now.unwrap_or(1.28)
    } else if wrap(to_eye + PAST - THUMB).abs() < wrap(to_eye - PAST - THUMB).abs() {
        to_eye + PAST
    } else {
        to_eye - PAST
    };
    let radius = fit.widest(fit.end - 11.5 * k) + 1.9 * k;
    let worth = |i: i32| {
        let off = i as f32 * 0.3;
        let angle = wanted + off;
        let (sin, cos) = angle.sin_cos();
        let near = |down: f32, far: f32| {
            let far = far * radius;
            around.above(base.point(-down, cos * far, sin * far), hand, Own::Outer)
        };
        let free = near(0.0, 1.35).min(near(0.8 * k, 1.8));
        let stays = now.map_or(0.0, |now| 0.08 * (1.0 - (angle - now).cos()));
        (
            0.45 * off.cos() + smoothstep(-0.003, 0.003 * k, free) - stays,
            angle,
        )
    };
    (-10..=10)
        .map(worth)
        .fold(
            (-9.0, wanted),
            |best, w| if w.0 > best.0 { w } else { best },
        )
        .1
}

struct Propeller {
    /// How fast it turns and where it is, in radians.
    spin: f32,
    angle: f32,
    /// How far the top of the stem is bent aside, in metres.
    bent: Vec3,
    bends: Vec3,
    /// The axis it turns about.
    axis: Vec3,
    /// 1 when the stem and the blades are as long as they can be, and how far the blades are bent
    /// back.
    fold: f32,
    flap: f32,
    /// Where the foot of the stem was, how fast it went and where the peak was.
    foot: Vec3,
    speed: Vec3,
    ahead: Vec3,
}

/// The two ways across an axis, the first towards the peak.
fn across(crown: &Crown, axis: Vec3) -> [Vec3; 2] {
    let first = (crown.ahead - axis * crown.ahead.dot(axis)).unit();
    [first, axis.cross(first)]
}

impl Propeller {
    fn new(crown: &Crown, k: f32, hand: usize) -> Self {
        Self {
            spin: if hand == RIGHT { 17.0 } else { -17.0 },
            angle: 0.5,
            bent: Vec3::ZERO,
            bends: Vec3::ZERO,
            axis: crown.up,
            fold: 1.0,
            flap: 0.0,
            foot: crown.top(k),
            speed: Vec3::ZERO,
            ahead: crown.ahead,
        }
    }

    fn step(&mut self, crown: &Crown, k: f32, around: &Surroundings, hand: usize, dt: f32) {
        /// The hand has not moved but jumped when it is faster, in metres a second.
        const JUMP: f32 = 5.0;
        let foot = crown.top(k);
        let went = (foot - self.foot) * (1.0 / dt);
        let jumped = went.len() > JUMP;
        let before = self.speed;
        self.speed = if jumped {
            Vec3::ZERO
        } else {
            before.lerp(went, share(45.0, dt))
        };
        let push = if jumped {
            Vec3::ZERO
        } else {
            (self.speed - before) * (1.0 / dt.max(0.006))
        };
        self.foot = foot;
        let long = STEM * k * self.fold * 0.001;
        self.swing(crown, push, long, dt);
        let own = self.blow(crown, jumped, hand, dt);
        let above = |p: Vec3| around.above(p, hand, Own::Outer);
        self.bounce(crown, k, own, above, long, dt);
    }

    /// The stem bends.
    fn swing(&mut self, crown: &Crown, push: Vec3, long: f32, dt: f32) {
        const SPRING: f32 = 58.0;
        const DAMPING: f32 = 2.0 * 0.26 * SPRING;
        let steps = (dt * 400.0).ceil().max(1.0);
        let h = dt / steps;
        let force = vec3(0.0, -3.0, 0.0) - push;
        let force = force - crown.up * force.dot(crown.up);
        for _ in 0..steps as usize {
            let pull = self.bent * (SPRING * SPRING) + self.bends * DAMPING;
            self.bends += (force - pull) * h;
            self.bent += self.bends * h;
        }
        self.bent -= crown.up * self.bent.dot(crown.up);
        let (far, most) = (self.bent.len(), long * 0.62);
        if far > most {
            self.bent = self.bent * (most / far);
            self.bends = self.bends * 0.6;
        }
        self.axis = (crown.up * long + self.bent * 1.5).unit();
    }

    /// The wind turns it and the bearing slows it down. The result is how fast the finger turns
    /// under it.
    fn blow(&mut self, crown: &Crown, jumped: bool, hand: usize, dt: f32) -> f32 {
        const WILD: f32 = 40.0;
        let turned = self.axis.dot(self.ahead.cross(crown.ahead)) / dt;
        let own = if jumped || turned.abs() > WILD {
            0.0
        } else {
            turned
        };
        self.ahead = crown.ahead;
        let along = self.speed.dot(self.axis);
        let aside = (self.speed.dot(self.speed) - along * along).max(0.0).sqrt();
        let side = if hand == RIGHT { 1.0 } else { -1.0 };
        let way = if self.spin.abs() > 1.5 {
            self.spin.signum()
        } else {
            side
        };
        let to = 40.0 * (1.5 * along * side + aside * way).tanh();
        self.spin += (to - self.spin) * share(7.5 * along.hypot(aside), dt);
        let free = (self.spin - own) * (-dt * 0.45).exp();
        self.spin = own + (free.abs() - 8.5 * dt).max(0.0).copysign(free);
        own
    }

    /// The blades come up against hands. `above` says how far a point is from them.
    fn bounce(
        &mut self,
        crown: &Crown,
        k: f32,
        own: f32,
        above: impl Fn(Vec3) -> f32,
        long: f32,
        dt: f32,
    ) {
        /// A blade that is nearer than this has hit something, in metres.
        const HIT: f32 = 0.0012;
        const LOOKS: f32 = 0.22;
        let hub = self.foot + crown.up * long + self.bent;
        let [x, y] = across(crown, self.axis);
        let room = above(hub);
        let blade = SPAN * k * self.fold * 0.001;
        let gap = |angle: f32| {
            let (sin, cos) = angle.sin_cos();
            let way = x * cos + y * sin;
            [0.95, -0.95, 0.55, -0.55]
                .iter()
                .map(|part| above(hub + way * (part * blade)))
                .fold(f32::MAX, f32::min)
        };
        let wanted = 0.40 + 0.60 * smoothstep(-0.001, 0.0045 * k, room);
        self.fold += (wanted - self.fold) * share(15.0, dt);
        let mut goes = (self.spin - own) * dt;
        let mut near = if room < 0.03 {
            gap(self.angle + goes)
        } else {
            1.0
        };
        if near < HIT {
            let on = self.angle + goes;
            let way = if gap(on + LOOKS) > gap(on - LOOKS) {
                1.0
            } else {
                -1.0
            };
            if (self.spin - own) * way < 0.0 {
                self.spin = own - (self.spin - own) * 0.28;
            }
            goes = way * (6.0 * dt).min(0.12);
            near = near.min(0.0);
        }
        let flap = if near < HIT {
            ((HIT - near) * 90.0).clamp(0.0, 0.55)
        } else {
            0.0
        };
        self.flap += (flap - self.flap) * share(18.0, dt);
        self.angle = wrap(self.angle + goes);
    }

    fn draw(&self, tailor: &mut Tailor, crown: &Crown, k: f32) {
        const BLUE: Tone = Tone::Dyed(Dye::Blue);
        const YELLOW: Tone = Tone::Dyed(Dye::Yellow);
        let foot = crown.top(k);
        let long = STEM * k * self.fold * 0.001;
        let on_stem = |t: f32| foot + crown.up * (long * t) + self.bent * (t * t);
        let small = k * (0.55 + 0.45 * self.fold);
        let axes = across(crown, self.axis);
        self.ball(tailor, axes, on_stem(0.12), 2.0 * small, BLUE);
        self.ball(tailor, axes, on_stem(0.58), 1.65 * small, YELLOW);
        let hub = foot + crown.up * long + self.bent;
        let span = SPAN * k * self.fold;
        for half_turn in [0.0, PI] {
            let (sin, cos) = (self.angle + half_turn).sin_cos();
            let out = axes[0] * cos + axes[1] * sin;
            let side = self.axis.cross(out);
            let blade = Net::sheet(14, 5, |i, j| {
                let s = 0.05 + 0.95 * (1.0 - (1.0 - i as f32 / 13.0).powf(1.7));
                let x = j as f32 / 2.0 - 1.0;
                let round = 1.0 - ((s - 0.70) / 0.30).clamp(0.0, 1.0).powi(2);
                let wide = 2.5 * small * (0.30 + 0.70 * smoothstep(0.0, 0.55, s));
                let wide = wide * round.max(0.0004).sqrt();
                let (sin, cos) = (0.72 - 0.30 * s).sin_cos();
                let lift = (0.10 - self.flap) * s * s * span;
                let off = out * (s * span)
                    + side * (x * wide * cos)
                    + self.axis * (lift + x * wide * sin);
                hub + off * 0.001
            });
            tailor.leaf(&blade, BLUE, 0.8);
        }
        let knob = hub + self.axis * (0.5 * small * 0.001);
        self.ball(tailor, axes, knob, 1.35 * small, YELLOW);
    }

    fn ball(&self, tailor: &mut Tailor, [x, y]: [Vec3; 2], at: Vec3, radius: f32, tone: Tone) {
        let r = radius * 0.001;
        let net = Net::round(9, 14, |i, j| {
            let (up, wide) = (PI * (0.02 + 0.96 * i as f32 / 8.0) - FRAC_PI_2).sin_cos();
            let (sin, cos) = (j as f32 / 14.0 * TAU).sin_cos();
            at + (self.axis * up + x * (wide * cos) + y * (wide * sin)) * r
        });
        tailor.net(&net, |_, _| tone, &outlined(0.7));
    }
}

impl Cap {
    pub fn new(finger: &IndexFinger, around: &Surroundings, hand: usize) -> Self {
        let angle = peak_angle(finger, around, hand, None);
        let crown = Crown::new(finger, angle, 0.0);
        Self {
            turning: Turning::new(angle),
            propeller: Propeller::new(&crown, finger.fit.size, hand),
            soft: 0.0,
        }
    }

    pub fn step(&mut self, finger: &IndexFinger, around: &Surroundings, hand: usize, dt: f32) {
        let to = peak_angle(finger, around, hand, Some(self.turning.angle));
        self.turning.step(to, &LOOSE, dt);
        let crown = Crown::new(finger, self.turning.angle, self.soft);
        self.propeller
            .step(&crown, finger.fit.size, around, hand, dt);
    }

    pub fn draw(&self, tailor: &mut Tailor, finger: &IndexFinger, hand: usize) {
        let k = finger.fit.size;
        let crown = Crown::new(finger, self.turning.angle, self.soft);
        let (pieces, peak) = if hand == RIGHT {
            ([Dye::Red, Dye::Blue, Dye::Yellow], Dye::Green)
        } else {
            ([Dye::Blue, Dye::Pink, Dye::Sky], Dye::Red)
        };
        let cloth = Net::round(13, AROUND, |i, j| {
            let a = j as f32 / AROUND as f32 * TAU;
            crown.cloth(i as f32 / 12.0 * 0.985, a, 0.0)
        });
        let piece = |j: usize| Tone::Dyed(pieces[(j + 3) % AROUND / 6 % 3]);
        tailor.net(&cloth, |_, j| piece(j), &outlined(1.0));
        let shade = Net::sheet(8, 23, |i, j| {
            crown.peak(i as f32 / 7.0, j as f32 / 11.0 - 1.0, k, self.soft)
        });
        let edges = outlined(1.0).outline(pen(0.6).tapers()).rows(&[7]);
        tailor.net(&shade, |_, _| Tone::Dyed(peak), &edges);
        for q in 0..6 {
            let a = (q as f32 + 0.5) / 6.0 * TAU;
            let seam: Vec<Vec3> = (0..10)
                .map(|i| crown.cloth(0.01 + i as f32 / 9.0 * 0.95, a, 0.2))
                .collect();
            tailor.line(&seam, pen(0.55));
        }
        let rim: Vec<Vec3> = (0..=AROUND)
            .map(|j| crown.cloth(0.0, j as f32 / AROUND as f32 * TAU, 0.1))
            .collect();
        tailor.line(&rim, pen(0.9));
        let stitch: Vec<Vec3> = (0..17)
            .map(|j| crown.peak(0.82, j as f32 / 10.0 - 0.8, k, self.soft))
            .collect();
        tailor.line(&stitch, pen(0.4).tapers());
        self.propeller.draw(tailor, &crown, k);
    }
}
