//! The cloth of the hands as something that other things lie on: how far they are from it, which
//! way it faces and how fast it goes.

use crate::glove::{Cage, Surface, SurfacePoint, Topology};
use crate::hand::Hand;
use crate::math::{Vec3, vec3};

/// The most points that count for one place.
const MOST: usize = 700;
/// After this many seconds, or this many metres, the frame before says nothing about the speed.
const STALE: f64 = 0.12;
const JUMP: f32 = 0.08;

/// The cloth of one hand in this frame and where it was in the one before.
#[derive(Default)]
struct Sheet {
    now: Vec<SurfacePoint>,
    before: Vec<Vec3>,
    laid: Option<f64>,
}

pub struct Cloth {
    /// The surface is smooth over this many metres.
    smooth: f64,
    surface: Surface,
    sheets: [Sheet; 2],
}

/// A point of the cloth: where it was, how far it went since, and which way it faces.
#[derive(Clone, Copy, Debug)]
struct Near {
    from: Vec3,
    went: Vec3,
    normal: Vec3,
}

/// The points of the cloth around one place.
#[derive(Default)]
pub struct Around {
    smooth: f64,
    points: Vec<Near>,
}

/// What the cloth is like at a place.
#[derive(Clone, Copy, Debug)]
pub struct Touch {
    /// How far the place is above the cloth; under 0 it is inside the hand. In metres.
    pub above: f64,
    pub normal: [f64; 3],
    /// 1 where the cloth is flat, and less where it faces many ways.
    pub firm: f64,
    /// How far the cloth goes in the whole frame, in metres.
    pub went: [f64; 3],
}

/// The same as a [`Touch`] in short numbers.
#[derive(Clone, Copy, Debug)]
pub struct Contact {
    pub above: f32,
    pub normal: Vec3,
    pub firm: f32,
    pub went: Vec3,
}

fn narrow(v: [f64; 3]) -> Vec3 {
    vec3(v[0] as f32, v[1] as f32, v[2] as f32)
}

fn wide(v: Vec3) -> [f64; 3] {
    [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Cloth {
    pub fn new(topology: &Topology, cage: &Cage) -> Self {
        Self {
            smooth: topology.style.pick(0.0030, 0.0052),
            surface: Surface::new(topology, cage),
            sheets: [Sheet::default(), Sheet::default()],
        }
    }

    /// Lays the cloth over hand `h` as it is at the time `now`.
    pub fn lay(&mut self, h: usize, hand: &Hand, cage: &mut Cage, now: f64) {
        let sheet = &mut self.sheets[h];
        if sheet.laid == Some(now) {
            return;
        }
        sheet.before.clear();
        sheet.before.extend(sheet.now.iter().map(|p| p.at));
        cage.drape(&hand.bones, hand.mirror());
        let eye = vec3(0.0, 0.0, 1.05);
        self.surface
            .lay(cage.points(), hand.mirror(), eye, &mut sheet.now);
        let fresh = sheet.laid.is_none_or(|t| now - t > STALE);
        let jumped = || (sheet.now[0].at - sheet.before[0]).len() > JUMP;
        if fresh || jumped() {
            sheet.before.clear();
            sheet.before.extend(sheet.now.iter().map(|p| p.at));
        }
        sheet.laid = Some(now);
    }

    pub fn surface(&self) -> &Surface {
        &self.surface
    }

    /// The points of the cloth of hand `h` as it is now.
    pub fn points(&self, h: usize) -> &[SurfacePoint] {
        &self.sheets[h].now
    }

    /// [`Self::around`] for a point of the picture.
    pub fn round(&self, hands: &[usize], place: Vec3, reach: f32, out: &mut Around) {
        self.around(hands, wide(place), f64::from(reach), out);
    }

    /// The points of `hands` that are less than `reach` metres from `place`.
    pub fn around(&self, hands: &[usize], place: [f64; 3], reach: f64, out: &mut Around) {
        let at = vec3(place[0] as f32, place[1] as f32, place[2] as f32);
        self.gather(hands, at, reach as f32, out);
        if !out.points.is_empty() {
            return;
        }
        // Nothing near: it is far from the hands or deep inside of one.
        let mut nearest = 0.0012;
        let mut inside = false;
        for &h in hands {
            for p in self.sheets[h].now.iter().step_by(7) {
                let away = at - p.at;
                if away.dot(away) < nearest {
                    nearest = away.dot(away);
                    inside = away.dot(p.normal) < 0.0;
                }
            }
        }
        if inside {
            self.gather(hands, at, nearest.sqrt() + 0.004, out);
        }
    }

    fn gather(&self, hands: &[usize], at: Vec3, reach: f32, out: &mut Around) {
        out.smooth = self.smooth;
        out.points.clear();
        for &h in hands {
            let sheet = &self.sheets[h];
            for (p, &from) in sheet.now.iter().zip(&sheet.before) {
                let away = p.at - at;
                if away.x.abs() <= reach && away.dot(away) <= reach * reach {
                    out.points.push(Near {
                        from,
                        went: p.at - from,
                        normal: p.normal,
                    });
                    if out.points.len() == MOST {
                        return;
                    }
                }
            }
        }
    }
}

impl Around {
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// [`Self::touch`] for a point of the picture.
    pub fn contact(&self, place: Vec3, part: f32) -> Option<Contact> {
        self.touch(wide(place), f64::from(part)).map(|t| Contact {
            above: t.above as f32,
            normal: narrow(t.normal),
            firm: t.firm as f32,
            went: narrow(t.went),
        })
    }

    /// The cloth at `place` when `part` of the frame is over. Near points count more, which makes
    /// a smooth surface of them.
    pub fn touch(&self, place: [f64; 3], part: f64) -> Option<Touch> {
        const FAR: f64 = 1.6e-3;
        let away = |p: &Near| {
            let (from, went) = (wide(p.from), wide(p.went));
            [0, 1, 2].map(|c| place[c] - from[c] - went[c] * part)
        };
        let nearest = self
            .points
            .iter()
            .map(|p| {
                let d = away(p);
                dot(d, d)
            })
            .fold(1.0, f64::min);
        if nearest > FAR {
            return None;
        }
        let sharp = 1.0 / (self.smooth * self.smooth);
        let limit = nearest + 6.0 * self.smooth * self.smooth;
        let (mut weight, mut above) = (0.0, 0.0);
        let (mut normal, mut went) = ([0.0; 3], [0.0; 3]);
        for p in &self.points {
            let d = away(p);
            let far = dot(d, d);
            if far > limit {
                continue;
            }
            let w = ((nearest - far) * sharp).exp();
            let (n, v) = (wide(p.normal), wide(p.went));
            weight += w;
            above += w * dot(d, n);
            for c in 0..3 {
                normal[c] += w * n[c];
                went[c] += w * v[c];
            }
        }
        let length = dot(normal, normal).sqrt().max(1e-9);
        Some(Touch {
            above: above / weight,
            normal: normal.map(|v| v / length),
            firm: length / weight,
            went: went.map(|v| v / weight),
        })
    }
}
