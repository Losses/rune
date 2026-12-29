//! A strip of cloth that hangs from a finger. It has weight, the wind catches it, the hand swings
//! it, and it lies on whatever it touches of both hands.
//!
//! Its middle is a row of nodes. In every small step each node goes on for itself. Then all
//! lengths are put right at once, so that nothing pulls back and forth, and what is inside a hand
//! comes out of it.

use std::f32::consts::TAU;

use super::mesh::{Net, bent};
use crate::cloth::{Around, Cloth};
use crate::hand::share;
use crate::math::{Vec3, vec3};
use crate::props::Props;

const STEP: f32 = 1.0 / 300.0;
/// Rounds of lengths and touches in each step.
const ROUNDS: usize = 4;
/// The hand has not swung but jumped when the strip begins so far from where it was, in metres.
const JUMP: f32 = 0.06;
/// How fast a part of the strip that is drawn turns at most, in radians a second.
const WHIP: f32 = 22.0;
/// How much of its way along the hand it loses where it lies on it.
const GRIP: f32 = 0.4;

/// What a strip is made of.
#[derive(Clone, Copy, Debug)]
pub struct Weave {
    pub nodes: usize,
    /// How far the nodes are apart, half its width and half its thickness, in metres.
    pub step: f32,
    pub half: f32,
    pub thick: f32,
    /// How fast it falls, in metres a second squared.
    pub weight: f32,
    /// How the air slows it down, everywhere and across its flat side.
    pub drag: f32,
    pub air: f32,
    /// How much its parts go together, and how little it bends.
    pub sticky: f32,
    pub stiff: f32,
    /// The part of the way of the hand that the air goes too.
    pub wake: f32,
    /// How much it keeps its own shape.
    pub keeps: f32,
}

/// Where a strip begins: the ends and the middle of its first edge, the way down and the way its
/// front faces.
#[derive(Clone, Copy, Debug)]
pub struct Hem {
    pub edge: [Vec3; 3],
    pub down: Vec3,
    pub front: Vec3,
}

/// What a strip can touch.
pub struct Room<'a> {
    pub cloth: &'a Cloth,
    /// The hands that are near.
    pub hands: &'a [usize],
    pub props: &'a Props,
}

struct Node {
    at: Vec3,
    /// Where it goes in this step.
    to: Vec3,
    speed: Vec3,
    front: Vec3,
    /// The part of its width that has room.
    wide: f32,
    /// How much it has been lying on a hand lately.
    lies: f32,
    /// The hand under it: how firm that is, 0 for none, its way out, how far out the node has to
    /// be and how fast the hand goes there.
    hit: f32,
    out: Vec3,
    limit: f32,
    flow: Vec3,
    /// The way from the node before to this one.
    way: Vec3,
    /// Where it is drawn, seen from the first node.
    drawn: Vec3,
    around: Around,
    /// The cloth round the place where it is drawn when that is somewhere else.
    around_drawn: Around,
}

/// How a node was drawn last: the way to it and the way across.
#[derive(Clone, Copy)]
struct Turn {
    way: Vec3,
    across: Vec3,
}

/// The first node goes only with the large movements of the hand. A hand that trembles does not
/// shake the strip.
struct Anchor {
    at: Vec3,
    speed: Vec3,
    real: Vec3,
}

pub struct Ribbon {
    pub weave: Weave,
    nodes: Vec<Node>,
    anchor: Anchor,
    /// Where the anchor was at the end of the frame before.
    from: Vec3,
    /// Time that is left over from it.
    left: f32,
    /// 1 or -1: which way across the first edge goes.
    hand: f32,
    /// It has jumped, so that nothing goes on from the last frame.
    cut: bool,
    turns: Vec<Turn>,
    /// The left edge, the middle and the right edge at every node, as they are drawn.
    rows: Vec<[Vec3; 3]>,
}

/// A point of a strip and the way its front faces there.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub at: Vec3,
    pub front: Vec3,
}

/// Takes `m` out of the cloth of a hand. `rounds` times, because the cloth is bent.
fn free(p: Vec3, around: &Around, thick: f32, rounds: usize) -> Vec3 {
    const FARTHEST: f32 = 0.030;
    let mut p = p;
    for _ in 0..rounds {
        let Some(c) = around.contact(p, 1.0) else {
            break;
        };
        let in_it = (thick * 0.8 - c.above).min(FARTHEST);
        if in_it <= 0.0 {
            break;
        }
        p += c.normal * in_it;
    }
    p
}

/// `to` or, when that is far from `from`, a way between them. Both are unit vectors.
fn turned(from: Vec3, to: Vec3, most: f32) -> Vec3 {
    let angle = from.dot(to).clamp(-1.0, 1.0).acos();
    if angle < 1e-4 {
        return to;
    }
    let by = most * (angle / most).tanh();
    let mut aside = to - from * from.dot(to);
    if aside.len() < 1e-3 {
        let other = if from.y.abs() < 0.9 {
            vec3(0.0, 1.0, 0.0)
        } else {
            vec3(1.0, 0.0, 0.0)
        };
        aside = from.cross(other);
    }
    let (sin, cos) = by.sin_cos();
    (from * cos + aside.unit() * sin).unit()
}

impl Ribbon {
    pub fn new(weave: Weave, hem: &Hem) -> Self {
        let [first, start, last] = hem.edge;
        let node = |i: usize| {
            let drawn = hem.down * (i as f32 * weave.step);
            Node {
                at: start + drawn,
                to: start + drawn,
                speed: Vec3::ZERO,
                front: hem.front,
                wide: 1.0,
                lies: 0.0,
                hit: 0.0,
                out: Vec3::ZERO,
                limit: 0.0,
                flow: Vec3::ZERO,
                way: hem.down,
                drawn,
                around: Around::default(),
                around_drawn: Around::default(),
            }
        };
        Self {
            weave,
            nodes: (0..weave.nodes).map(node).collect(),
            anchor: Anchor {
                at: start,
                speed: Vec3::ZERO,
                real: start,
            },
            from: start,
            left: 0.0,
            hand: across(hem, last - first),
            cut: true,
            turns: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Lets `dt` seconds pass. `under` is another strip that lies below this one, `lap` metres
    /// under it.
    pub fn step(&mut self, dt: f32, hem: &Hem, room: &Room, under: Option<(&Self, f32)>) {
        let real = hem.edge[1];
        self.anchor.follow(real, dt);
        let to = self.anchor.at;
        let hand = across(hem, hem.edge[2] - hem.edge[0]);
        self.cut |= hand != self.hand;
        self.hand = hand;
        let hop = to - self.from;
        if hop.len() > JUMP {
            self.cut = true;
            self.from = to;
            for node in &mut self.nodes {
                node.at += hop;
                node.speed = Vec3::ZERO;
            }
        }
        self.swing(dt, to, hem, room, under);
        self.show(dt, real - to, hem, room);
    }

    fn swing(&mut self, dt: f32, to: Vec3, hem: &Hem, room: &Room, under: Option<(&Self, f32)>) {
        let w = self.weave;
        let n = w.nodes;
        let late = self.left;
        let steps = ((dt + late) / STEP) as usize;
        self.left = dt + late - steps as f32 * STEP;
        let speed = (to - self.from) * (1.0 / dt);
        let wind = speed * w.wake;
        let reach = 0.0075 + w.half + (speed.len() * dt * 0.5).min(0.02);
        for node in &mut self.nodes[1..] {
            room.cloth
                .round(room.hands, node.at, reach, &mut node.around);
        }
        let (heavy, across) = (share(w.drag, STEP), share(w.air, STEP));
        let (sticky, turns) = (share(w.sticky, STEP), share(16.0, STEP));
        for step in 1..=steps {
            let part = ((step as f32 * STEP - late) / dt).clamp(0.0, 1.0);
            let start = self.from.lerp(to, part);
            self.nodes[0].to = start;
            for (i, node) in self.nodes.iter_mut().enumerate().skip(1) {
                node.speed.y -= w.weight * STEP;
                let own = start + hem.down * (i as f32 * w.step);
                let keeps = w.keeps * (1.0 - 0.7 * i as f32 / n as f32) * STEP;
                node.speed += (own - node.at) * keeps;
                node.speed -= (node.speed - wind) * heavy;
                node.speed -= node.front * ((node.speed - wind).dot(node.front) * across);
                node.to = node.at + node.speed * STEP;
                node.hit = 0.0;
            }
            self.unfold(hem);
            for round in 0..ROUNDS {
                self.tighten();
                self.touch(part, dt, round % 2 == 0, under);
            }
            self.make_room(part);
            for i in 2..n - 1 {
                let beside = (self.nodes[i - 1].wide + self.nodes[i + 1].wide) / 2.0;
                let node = &mut self.nodes[i];
                node.wide += (beside - node.wide) * 0.12;
            }
            for node in self.nodes[1..].iter_mut().filter(|node| node.hit > 0.05) {
                let slip = node.to - node.at - node.flow * STEP;
                let slip = slip - node.out * slip.dot(node.out);
                node.to -= slip * (GRIP * node.hit);
            }
            self.tighten();
            self.settle(turns);
            for i in 1..n {
                let before = self.nodes[i - 1].speed;
                let beside = match self.nodes.get(i + 1) {
                    Some(after) if i > 1 => (before + after.speed) * 0.5,
                    Some(after) => after.speed,
                    None => before,
                };
                let node = &mut self.nodes[i];
                node.speed += (beside - node.speed) * sticky;
            }
            self.face(hem.front, turns);
        }
        // Where it is drawn goes after the nodes, without anything faster than eight times a
        // second.
        let first = self.nodes[0].at;
        self.nodes[0].drawn = Vec3::ZERO;
        for node in &mut self.nodes[1..] {
            let off = node.at - first - node.drawn;
            node.drawn += off * share(26.0 + off.len() * 9000.0, dt);
        }
        self.from = to;
    }

    /// Sharp bends open a little.
    fn unfold(&mut self, hem: &Hem) {
        let w = self.weave;
        for i in 1..w.nodes - 1 {
            let (before, after) = (self.nodes[i - 1].to, self.nodes[i + 1].to);
            let by = ((before + after) * 0.5 - self.nodes[i].to) * w.stiff;
            self.nodes[i].to += by;
            self.nodes[i + 1].to -= by * 0.5;
        }
        let first = self.nodes[0].to + hem.down * w.step;
        let node = &mut self.nodes[1];
        node.to += (first - node.to) * 0.12;
    }

    /// Gives all parts their length again. The pull in all of them is one system of equations
    /// with three diagonals, so that every part feels the others at once.
    fn tighten(&mut self) {
        const MOST: usize = 24;
        let n = self.nodes.len();
        let (mut diagonal, mut beside, mut pull) = ([0.0f32; MOST], [0.0f32; MOST], [0.0f32; MOST]);
        for i in 1..n {
            let way = self.nodes[i].to - self.nodes[i - 1].to;
            let length = way.len().max(1e-9);
            self.nodes[i].way = way * (1.0 / length);
            pull[i] = length - self.weave.step;
            diagonal[i] = if i == 1 { 1.0 } else { 2.0 };
            if i > 1 {
                beside[i] = -self.nodes[i].way.dot(self.nodes[i - 1].way);
                let share = beside[i] / diagonal[i - 1];
                diagonal[i] -= share * beside[i];
                pull[i] -= share * pull[i - 1];
            }
            diagonal[i] += 1e-6;
        }
        pull[n - 1] /= diagonal[n - 1];
        for i in (1..n - 1).rev() {
            pull[i] = (pull[i] - beside[i + 1] * pull[i + 1]) / diagonal[i];
        }
        for i in 1..n {
            let by = self.nodes[i].way * pull[i];
            self.nodes[i].to -= by;
            if i > 1 {
                self.nodes[i - 1].to += by;
            }
        }
    }

    /// Nodes that are inside a hand come out. `looks` measures the cloth anew.
    fn touch(&mut self, part: f32, dt: f32, looks: bool, under: Option<(&Self, f32)>) {
        let thick = self.weave.thick;
        for i in 1..self.nodes.len() {
            if let Some((under, lap)) = under {
                let by = under.lifts(self, i, lap);
                self.nodes[i].to += by;
            }
            let node = &mut self.nodes[i];
            if looks {
                node.hit = 0.0;
                let near = |above: &f32| *above < thick * 2.2;
                let contact = node.around.contact(node.to, part);
                if let Some(c) = contact.filter(|c| near(&c.above)) {
                    let deep = 1.0 - ((c.above - thick) / (thick * 1.2)).max(0.0);
                    node.hit = c.firm * deep;
                    node.out = c.normal;
                    node.limit = c.normal.dot(node.to) - c.above + thick;
                    node.flow = c.went * (1.0 / dt);
                }
            }
            if node.hit > 0.0 {
                let inside = node.limit - node.out.dot(node.to);
                node.to += node.out * inside.max(0.0);
            }
        }
    }

    /// How a node of `upper`, which lies on this strip, has to move so that the two do not mix.
    fn lifts(&self, upper: &Self, i: usize, lap: f32) -> Vec3 {
        const FASTEST: f32 = 0.0012;
        let p = upper.nodes[i].to;
        let far = |k: usize| {
            let away = p - self.nodes[k].at;
            away.dot(away)
        };
        let n = self.nodes.len();
        let k = (1..n).fold(1, |best, k| if far(k) < far(best) { k } else { best });
        if far(k) > 4.0 * self.weave.half * self.weave.half {
            return Vec3::ZERO;
        }
        let node = &self.nodes[k];
        let along = (self.nodes[(k + 1).min(n - 1)].at - self.nodes[k - 1].at).unit();
        let away = p - node.at;
        let (ahead, high) = (away.dot(along), away.dot(node.front));
        let aside = (away.dot(away) - ahead * ahead - high * high)
            .max(0.0)
            .sqrt();
        let both = self.weave.half * node.wide + upper.weave.half * upper.nodes[i].wide;
        let over = ((both - aside) / (0.5 * both)).clamp(0.0, 1.0) * (i as f32 / 3.0).min(1.0);
        let need = lap * over;
        if high >= need {
            return Vec3::ZERO;
        }
        node.front * (need - high).min(FASTEST)
    }

    /// Where an edge is inside a hand the strip leans over and moves aside. Where neither edge has
    /// room it gets narrow.
    fn make_room(&mut self, part: f32) {
        const DEEPEST: f32 = 0.006;
        const HARDLY: f32 = 0.0006;
        let w = self.weave;
        let rim = w.thick * 0.85;
        let last = self.nodes.len() - 1;
        for i in 1..=last {
            let mut want = 1.0;
            let along = (self.nodes[(i + 1).min(last)].to - self.nodes[i - 1].to).unit();
            let node = &mut self.nodes[i];
            let across = along.cross(node.front);
            let half = w.half * node.wide;
            let (mut turn, mut aside) = (0.0, Vec3::ZERO);
            let (mut edges, mut worst) = (0, 0.0f32);
            for side in [-1.0, 1.0] {
                let edge = node.to + across * (half * side);
                let Some(c) = node.around.contact(edge, part) else {
                    continue;
                };
                let deep = (rim - c.above).min(DEEPEST);
                if deep <= 0.0 {
                    continue;
                }
                edges += 1;
                worst = worst.max(deep);
                turn += side * deep * c.normal.dot(node.front) / half;
                aside += c.normal * deep;
            }
            if edges > 0 {
                let by = (turn * 0.45).clamp(-0.05, 0.05);
                node.front = (node.front - across * by).unit();
                node.to += aside * 0.40;
                want = node.wide;
                if worst > HARDLY {
                    let less = if edges > 1 { 1.0 } else { 0.6 };
                    want = (node.wide - (worst - HARDLY) / w.half * less).max(0.30);
                }
            }
            node.wide += (want - node.wide) * if want < node.wide { 0.35 } else { 0.03 };
        }
    }

    /// The step is over.
    fn settle(&mut self, turns: f32) {
        const FASTEST: f32 = 3.5;
        self.nodes[0].at = self.nodes[0].to;
        for node in &mut self.nodes[1..] {
            node.speed = (node.to - node.at) * (1.0 / STEP);
            if node.hit > 0.05 {
                node.speed += (node.flow - node.speed) * (0.75 * node.hit);
            }
            let speed = node.speed.len();
            if speed > FASTEST {
                node.speed = node.speed * (FASTEST / speed);
            }
            node.at = node.to;
            node.lies += (node.hit - node.lies) * turns;
        }
    }

    /// The front of each node goes with the one before, or with the hand that it lies on.
    fn face(&mut self, first: Vec3, turns: f32) {
        let last = self.nodes.len() - 1;
        for i in 1..=last {
            let along = (self.nodes[(i + 1).min(last)].at - self.nodes[i - 1].at).unit();
            let before = if i > 1 {
                self.nodes[i - 1].front
            } else {
                first
            };
            let node = &mut self.nodes[i];
            let out = if node.out.dot(node.front) < 0.0 {
                -node.out
            } else {
                node.out
            };
            let to = before * (1.0 - node.lies) + out * node.lies;
            node.front += (to - node.front) * turns;
            let flat = node.front - along * node.front.dot(along);
            if flat.len() > 1e-4 {
                node.front = flat.unit();
            }
        }
    }

    /// Lays out what is drawn: the nodes without anything sudden, and outside of the hands.
    fn show(&mut self, dt: f32, gap: Vec3, hem: &Hem, room: &Room) {
        let w = self.weave;
        let n = w.nodes;
        let most = (WHIP * dt).max(1e-4);
        let old = if self.cut {
            Vec::new()
        } else {
            std::mem::take(&mut self.turns)
        };
        self.cut = false;
        let walls = room.props.has_walls();
        let dodge = |p: Vec3| -> Vec3 {
            const FARTHEST: f32 = 0.06;
            let Some(wall) = room.props.wall(p) else {
                return p;
            };
            let inside = w.thick * 0.8 - wall.above;
            if inside > 0.0 && inside < FARTHEST {
                p + wall.out * inside
            } else {
                p
            }
        };
        // The first nodes make up for what the anchor does not go with.
        let start = self.anchor.at;
        let place = |i: usize, node: &Node| start + node.drawn + gap * (-(i as f32) / 1.6).exp();
        let places: Vec<Vec3> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| place(i, node))
            .collect();
        let mut line = vec![places[0]];
        let mut ways = vec![hem.down];
        // Whether a node has gone so far that it looks for the cloth round it anew.
        let mut elsewhere = vec![false; n];
        for i in 1..n {
            let way = places[i] - places[i - 1];
            let far = way.len().max(1e-9);
            let length = far.min(w.step * 1.08);
            let mut way = way * (1.0 / far);
            if let Some(old) = old.get(i) {
                way = turned(old.way, way, most);
            }
            let before = line[i - 1];
            let mut p = before + way * length;
            let node = &mut self.nodes[i];
            if (p - node.at).len() > 0.004 {
                elsewhere[i] = true;
                let reach = 0.012 + w.half;
                room.cloth
                    .round(room.hands, p, reach, &mut node.around_drawn);
            }
            let around = node.nearby(elsewhere[i]);
            if walls || !around.is_empty() {
                for round in 0..3 {
                    let was = p;
                    p = free(dodge(p), around, w.thick, 1);
                    if round < 2 {
                        if p == was {
                            break;
                        }
                        p = before + (p - before).unit() * length;
                    }
                }
            }
            line.push(p);
            ways.push((p - before).unit());
        }
        self.rows.clear();
        self.rows.push(hem.edge);
        self.turns.clear();
        for i in 0..n {
            let p = line[i];
            let along = (line[(i + 1).min(n - 1)] - line[i.saturating_sub(1)]).unit();
            let front = if i > 0 {
                self.nodes[i].front
            } else {
                hem.front
            };
            let mut across = along.cross(front).unit();
            if let Some(old) = old.get(i).filter(|_| i > 0) {
                across = turned(old.across, across, most);
                across = (across - along * across.dot(along)).unit();
            }
            self.turns.push(Turn {
                way: ways[i],
                across,
            });
            if i > 0 {
                let node = &self.nodes[i];
                let half = w.half * self.hand * node.wide;
                let around = node.nearby(elsewhere[i]);
                self.rows.push(
                    [-1.0, 0.0, 1.0]
                        .map(|side| free(dodge(p + across * (half * side)), around, w.thick, 2)),
                );
            }
        }
    }

    /// Whether it has been laid out, so that it can be drawn.
    pub fn is_shown(&self) -> bool {
        !self.rows.is_empty()
    }

    /// The line across the strip at `along`, from 0 at its beginning to 1.
    pub fn line(&self, along: f32) -> Line {
        let last = self.rows.len() - 1;
        let y = along.clamp(0.0, 1.0) * last as f32;
        let i = (y as usize).min(last - 1);
        let t = y - i as f32;
        let (t2, t3) = (t * t, t * t * t);
        let shares = [
            0.5 * (2.0 * t2 - t - t3),
            0.5 * (2.0 - 5.0 * t2 + 3.0 * t3),
            0.5 * (t + 4.0 * t2 - 3.0 * t3),
            0.5 * (t3 - t2),
        ];
        let rows = [i.saturating_sub(1), i, i + 1, (i + 2).min(last)].map(|k| &self.rows[k]);
        let mut points = [Vec3::ZERO; 3];
        for (row, share) in rows.into_iter().zip(shares) {
            for (p, q) in points.iter_mut().zip(row) {
                *p += *q * share;
            }
        }
        Line {
            points,
            down: rows[2][1] - rows[1][1],
        }
    }

    /// The point at `along` and `across`, which goes from -1 to 1.
    pub fn spot(&self, along: f32, across: f32) -> Spot {
        self.line(along).spot(across)
    }

    /// The strip with its thickness: `half` gives the part of its width at every place along it
    /// and `thick` is half its thickness in millimetres. `along` says where a point is really, and
    /// `fold` how far it is out of the plane, both by the place along and across it.
    pub fn slab(
        &self,
        rows: usize,
        thick: f32,
        half: impl Fn(f32) -> f32,
        along: impl Fn(f32, f32) -> f32,
        fold: impl Fn(f32, f32) -> f32,
    ) -> Net {
        const ROUND: usize = 14;
        Net::round(rows, ROUND, |i, j| {
            let s = i as f32 / (rows - 1) as f32;
            let (sin, cos) = (j as f32 / ROUND as f32 * TAU).sin_cos();
            let side = bent(cos, 0.7);
            let spot = self.spot(along(s, side), side * half(s));
            spot.at + spot.front * ((sin * thick + fold(s, side)) * 0.001)
        })
    }
}

/// A line across a strip.
pub struct Line {
    points: [Vec3; 3],
    down: Vec3,
}

impl Line {
    pub fn spot(&self, x: f32) -> Spot {
        let [l, m, r] = self.points;
        let at = l * (x * (x - 1.0) / 2.0) + m * (1.0 - x * x) + r * (x * (x + 1.0) / 2.0);
        let across = l * (x - 0.5) + m * (-2.0 * x) + r * (x + 0.5);
        Spot {
            at,
            front: self.down.cross(across).unit(),
        }
    }
}

impl Node {
    fn nearby(&self, elsewhere: bool) -> &Around {
        if elsewhere {
            &self.around_drawn
        } else {
            &self.around
        }
    }
}

impl Anchor {
    fn follow(&mut self, real: Vec3, dt: f32) {
        const LOST: f32 = 0.05;
        if (real - self.at).len() > LOST {
            *self = Self {
                at: real,
                speed: Vec3::ZERO,
                real,
            };
            return;
        }
        let speed = (real - self.real) * (1.0 / dt);
        self.speed += (speed - self.speed) * share(13.0, dt);
        let pace = TAU * (2.4 + 120.0 * (self.speed.len() - 0.02).max(0.0));
        self.at += (real - self.at) * share(pace, dt);
        self.real = real;
    }
}

/// 1 when the first edge goes the way that the front and the way down make, and else -1.
fn across(hem: &Hem, edge: Vec3) -> f32 {
    if hem.down.cross(hem.front).dot(edge) < 0.0 {
        -1.0
    } else {
        1.0
    }
}
