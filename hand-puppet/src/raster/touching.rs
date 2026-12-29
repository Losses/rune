//! The lines where hands, their parts and what they hold touch. Neither hides the other there and
//! there is no outline, so that they are found in the finished picture.

use std::array;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::mem;

use super::{Area, Palette, Picture, TIP_BIT, bytes, group_of, is_finger, is_hand, whole};
use crate::glove::PALM_PART;
use crate::math::smoothstep;
use crate::style::Style;

/// How many pixels a part goes on for at the least behind the place where it was met.
const SOLID: [i32; 2] = [2, 4];
/// The bits of things that are near a pixel, for the hand on the left. The fingers have one each,
/// then the palm, the outer half of any finger, and the first group of props. Those of the other
/// hand and the other group are [`NEXT`] higher.
const FINGERS: u16 = 0x1f;
const TIPS: u16 = 0x40;
const HAND_BITS: u16 = 0x7f;
const PROPS: u16 = 0x80;
const NEXT: u8 = 8;

/// How much higher the bits of the group of something are.
fn shift(id: u8) -> u8 {
    (group_of(id) & 1) * NEXT
}

/// The bits of all numbers there are.
pub fn bits() -> [u16; 256] {
    array::from_fn(|id| {
        let id = id as u8;
        let bits = match id {
            0 => return 0,
            _ if !is_hand(id) => PROPS,
            _ if is_finger(id) && id & TIP_BIT != 0 => 1 << (id & 7) | TIPS,
            _ => 1 << (id & 7),
        };
        bits << shift(id)
    })
}

/// The bits of what there may be a line between and `own`. `mixed` has the bits of the groups of
/// props with more than one thing.
fn partners(own: u8, fingers: bool, mixed: u16) -> u16 {
    if own == 0 {
        return 0;
    }
    let shift = shift(own);
    if !is_hand(own) {
        let same = PROPS << shift;
        return !same | if fingers { same & mixed } else { 0 };
    }
    // A finger has no line where it goes into its palm, but the palm has one under a fingertip.
    let same = match own & 7 {
        _ if !fingers => 0,
        PALM_PART => TIPS,
        finger => FINGERS & !(1 << finger),
    };
    !(HAND_BITS << shift) | same << shift
}

/// The way from a pixel to another one near it.
#[derive(Clone, Copy)]
struct Step {
    dx: i32,
    dy: i32,
    /// The same in a row of all pixels.
    along: isize,
}

impl Step {
    /// `width` is that of the picture.
    fn new(dx: i32, dy: i32, width: usize) -> Self {
        let along = dy as isize * width as isize + dx as isize;
        Self { dx, dy, along }
    }
}

/// The pixels round one that tell how far a border is, with their weights.
struct Brush {
    /// Half the width of the line, in pixels, and how far the brush goes.
    half: f32,
    reach: f32,
    bristles: Vec<(Step, f32)>,
}

impl Brush {
    fn new(half: f32, width: usize) -> Self {
        let reach = half + 2.0;
        let r = reach.ceil() as i32;
        let bristles = (-r..=r)
            .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
            .map(|(dx, dy)| {
                let far = (dx as f32).hypot(dy as f32);
                let weight = (reach - far + 0.5).clamp(0.0, 1.0);
                (Step::new(dx, dy, width), weight)
            })
            .filter(|b| b.1 > 0.0)
            .collect();
        Self {
            half,
            reach,
            bristles,
        }
    }
}

/// The ways to look from a pixel: for each one the pixels on it, nearest first.
struct Rays {
    ways: Vec<Vec<Step>>,
}

impl Rays {
    /// `count` ways within `turn` radians, `far` pixels each, in a picture of `width`.
    fn new(count: usize, turn: f32, far: i32, width: usize, round: impl Fn(f32) -> f32) -> Self {
        let way = |n: usize| {
            let (dy, dx) = (n as f32 * turn / count as f32).sin_cos();
            (0..=far)
                .map(|k| {
                    let [dx, dy] = [dx, dy].map(|d| round(d * k as f32) as i32);
                    Step::new(dx, dy, width)
                })
                .collect()
        };
        Self {
            ways: (0..count).map(way).collect(),
        }
    }
}

impl Picture {
    /// Where two hands touch, or a hand and what it holds, neither hides the other and there is no
    /// outline. Draw the line between them, as wide as the outline. On the toon glove the same goes
    /// for fingers that lie side by side and for the tip of one that is pressed into the palm.
    pub fn seams(&mut self, line: f32, palette: &Palette) {
        const WAYS: usize = 16;
        let half = (line * 0.5).min(12.0);
        let reach = (half + 0.5).ceil() as i32 * 2;
        let fingers = self.style == Style::Toon;
        let Some(area) = self.busy() else {
            return;
        };
        let mut nearby = mem::take(&mut self.nearby);
        nearby.look(
            self.level,
            &self.owner,
            self.width,
            area,
            reach as usize,
            &self.bits,
        );
        let mixed = (0..2)
            .filter(|&group| self.bodies[group].count_ones() > 1)
            .fold(0, |all, group| all | PROPS << (group * usize::from(NEXT)));
        let partners: [u16; 256] = array::from_fn(|own| partners(own as u8, fingers, mixed));
        let rays = Rays::new(WAYS, TAU, reach + SOLID[1], self.width, f32::round);
        // The palm has the line to itself: the finger covers its other half.
        let (brush, on_palm) = (
            Brush::new(half, self.width),
            Brush::new(half * 2.0, self.width),
        );
        // Two more than the farthest ray and the largest brush.
        let margin = (reach + SOLID[1]).max(on_palm.reach.ceil() as i32) as usize + 2;
        let mut found: Vec<(usize, f32)> = Vec::new();
        for y in area.from[1]..area.to[1] {
            for (x, near) in (area.from[0]..).zip(nearby.row(y)) {
                let i = y * self.width + x;
                let own = whole(self.owner[i]);
                if own == 0 || near & partners[usize::from(own)] == 0 {
                    continue;
                }
                let spot = Spot::new([x, y], [self.width, self.height], margin);
                let Some(seam) = self.neighbour(spot, own, reach, &rays) else {
                    continue;
                };
                let brush = match seam.meeting {
                    Meeting::Side => &brush,
                    Meeting::Palm => &on_palm,
                };
                let a = self.touching(spot, own, seam, brush);
                if a > 0.0 {
                    found.push((i, a));
                }
            }
        }
        self.nearby = nearby;
        for (i, a) in found {
            self.over(i, palette.ink, a);
        }
    }

    /// Where there is something.
    fn busy(&self) -> Option<Area> {
        let areas = self.hands.iter().chain(&self.props).copied();
        areas.reduce(|all, area| all.with(&area))
    }

    /// Fill narrow slits of background between two parts of a hand with ink: the bottom of the gap
    /// between two fingers, or where fingertips meet.
    pub fn fill_slits(&mut self, line: f32, palette: &Palette) {
        /// The widest slit, in outline widths.
        const WIDEST: f32 = 1.15;
        const WAYS: usize = 6;
        let widest = (line * WIDEST).min(24.0);
        let steps = widest.floor() as i32;
        let far = steps + SOLID[1];
        let nearest = |v: f32| (v + 0.5).floor();
        let there = Rays::new(WAYS, PI, far, self.width, nearest);
        let back = Rays::new(WAYS, PI, far, self.width, |v| nearest(-v));
        let Some(area) = self.busy() else {
            return;
        };
        let mut nearby = mem::take(&mut self.nearby);
        nearby.look(
            self.level,
            &self.owner,
            self.width,
            area,
            steps as usize,
            &self.bits,
        );
        let mut found = Vec::new();
        {
            for y in area.from[1]..area.to[1] {
                for (x, near) in (area.from[0]..).zip(nearby.row(y)) {
                    let i = y * self.width + x;
                    if self.owner[i] != 0 || *near == 0 {
                        continue;
                    }
                    let spot = Spot::new([x, y], [self.width, self.height], far as usize);
                    let covered =
                        |way: &[Step], k: i32| self.owner[spot.after(way[k as usize])] != 0;
                    let nearest = |way: &[Step]| (1..=steps).find(|&k| covered(way, k));
                    // A notch in the edge is no slit: it goes on being cloth behind it.
                    let slit = there.ways.iter().zip(&back.ways).any(|(there, back)| {
                        let (Some(p), Some(q)) = (nearest(there), nearest(back)) else {
                            return false;
                        };
                        (p + q) as f32 <= widest + 1.0
                            && SOLID
                                .iter()
                                .all(|more| covered(there, p + more) && covered(back, q + more))
                    });
                    if slit {
                        found.push(i);
                    }
                }
            }
        }
        self.nearby = nearby;
        let ink = bytes(palette.ink, 1.0);
        for i in found {
            self.pixels[i] = ink;
        }
    }

    /// The nearest part within `reach` pixels of a point of `own` that a line belongs between.
    fn neighbour(&self, spot: Spot, own: u8, reach: i32, rays: &Rays) -> Option<Seam> {
        let ties = &self.ties.of[usize::from(own)];
        let mut best: Option<(f32, Seam)> = None;
        for way in &rays.ways {
            let there = |k: i32| self.owner[spot.after(way[k as usize])];
            let nearest = best.map_or(f32::MAX, |b| b.0);
            let (mut slit, mut left) = (0, false);
            for k in 1..=reach {
                let far = if slit > 0 {
                    slit as f32 + (k - slit) as f32 * 0.5
                } else {
                    k as f32
                };
                if far >= nearest {
                    break;
                }
                let raw = there(k);
                if raw == 0 {
                    if slit == 0 {
                        slit = k;
                    }
                    continue;
                }
                let tie = ties[usize::from(raw)];
                let two = tie & GROUP == 0;
                if tie & MEETS != 0 && (two || !left) {
                    let other = whole(raw);
                    let with_it = &self.ties.of[usize::from(other)];
                    let same = if two { GROUP } else { WHOLE };
                    let solid = SOLID
                        .iter()
                        .all(|&more| with_it[usize::from(there(k + more))] & same != 0);
                    if solid {
                        let seam = Seam {
                            other,
                            meeting: if tie & UNDER != 0 {
                                Meeting::Palm
                            } else {
                                Meeting::Side
                            },
                            open: slit > 0,
                        };
                        best = Some((far, seam));
                    }
                    break;
                }
                if two || slit > 0 {
                    break;
                }
                // The root of a finger is one with its palm. Behind it there may be the other hand.
                left |= tie & WHOLE == 0;
            }
        }
        best.map(|b| b.1)
    }

    /// How much of the line along a seam is on this pixel. The share of either side round it tells
    /// how far the border is, which keeps the line smooth.
    fn touching(&self, spot: Spot, own: u8, seam: Seam, brush: &Brush) -> f32 {
        let two = group_of(own) != group_of(seam.other);
        let on_palm = seam.meeting == Meeting::Palm;
        let same = if two { GROUP } else { WHOLE };
        let our_ties = &self.ties.of[usize::from(own)];
        let their_ties = &self.ties.of[usize::from(seam.other)];
        let side = |raw: u8| {
            if our_ties[usize::from(raw)] & same != 0 {
                Side::Ours
            } else if their_ties[usize::from(raw)] & same != 0 {
                Side::Theirs
            } else {
                Side::Neither
            }
        };
        // One well in front of the other hides it, and the outline draws the line. Two hands have
        // the two overlap for longer, so that nothing is missing where one takes over.
        let [behind, before] = if two {
            [[0.0017, 0.0036], [0.0032, 0.0062]]
        } else {
            [[0.0003, 0.0011], [0.0022, 0.0045]]
        };
        let Brush { half, reach, .. } = *brush;
        let (mut ours, mut theirs, mut tip, mut open) = (0.0, 0.0, 0.0, 0.0);
        for &(step, w) in &brush.bristles {
            let raw = self.owner[spot.after(step)];
            if raw == 0 {
                open += w;
                continue;
            }
            match side(raw) {
                Side::Ours => ours += w,
                Side::Theirs => {
                    theirs += w;
                    tip += if raw & TIP_BIT != 0 { w } else { 0.0 };
                }
                Side::Neither => {}
            }
        }
        if theirs <= 0.0 {
            return 0.0;
        }
        let tip = tip / theirs.max(0.001);
        if seam.open {
            ours += open * 0.5;
            theirs += open * 0.5;
        }
        let u = (0.5 - theirs / (ours + theirs)).clamp(0.0, 0.5);
        let off = u * FRAC_PI_2 * (1.0 + 0.25 * (2.0 * u).powi(4)) * reach;
        let ink = (half - off + 0.5).clamp(0.0, 1.0);
        if ink <= 0.0 {
            return 0.0;
        }
        // Most pixels have no ink. Only for the others it matters which side is in front.
        let (mut level, mut pairs) = (0.0, 0.0);
        for &(step, w) in &brush.bristles {
            let at = spot.after(step);
            let Step { dx, dy, .. } = step;
            let raw = self.owner[at];
            let here = side(raw);
            if here == Side::Neither {
                continue;
            }
            for (ex, ey) in [(1, 0), (0, 1)] {
                let mut next = spot.beside(dx + ex, dy + ey);
                if self.owner[next] == 0 && seam.open {
                    next = spot.beside(dx + ex * 2, dy + ey * 2);
                }
                let there = side(self.owner[next]);
                if there == Side::Neither || there == here {
                    continue;
                }
                let step = self.depth(next) - self.depth(at);
                let step = if here == Side::Ours { step } else { -step };
                level += w * if step > 0.0 {
                    1.0 - smoothstep(behind[0], behind[1], step)
                } else {
                    1.0 - smoothstep(before[0], before[1], -step)
                };
                pairs += w;
            }
        }
        if pairs <= 0.0 {
            return 0.0;
        }
        let ink = ink * smoothstep(0.15, 0.6, level / pairs);
        if on_palm {
            // It ends where the outer half of the finger does, without a blot.
            ink * smoothstep(0.75, 0.99, tip)
        } else {
            ink
        }
    }
}

/// A pixel, and whether all that is looked at round it is in the picture.
#[derive(Clone, Copy)]
struct Spot {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    /// Where it is in a row of all pixels.
    at: usize,
    inside: bool,
}

impl Spot {
    /// Nothing farther than `reach` columns and rows away is looked at.
    fn new([x, y]: [usize; 2], [width, height]: [usize; 2], reach: usize) -> Self {
        let within = |at: usize, size: usize| at >= reach && at + reach < size;
        Self {
            x: x as i32,
            y: y as i32,
            width: width as i32,
            height: height as i32,
            at: y * width + x,
            inside: within(x, width) && within(y, height),
        }
    }

    /// The pixel a step from this one, or the nearest at the rim.
    #[inline(always)]
    fn after(&self, step: Step) -> usize {
        if self.inside {
            self.at.wrapping_add_signed(step.along)
        } else {
            self.beside(step.dx, step.dy)
        }
    }

    /// The pixel so far from this one, or the nearest at the rim.
    #[inline(always)]
    fn beside(&self, dx: i32, dy: i32) -> usize {
        let (mut x, mut y) = (self.x + dx, self.y + dy);
        if !self.inside {
            x = x.clamp(0, self.width - 1);
            y = y.clamp(0, self.height - 1);
        }
        (y * self.width + x) as usize
    }
}

/// The other thing is of the same group.
const GROUP: u8 = 1;
/// It is the same part.
const WHOLE: u8 = 2;
/// There may be a line between the two.
const MEETS: u8 = 4;
/// That line is the one of a fingertip on this palm.
const UNDER: u8 = 8;

/// What every number in a picture is to every other: [`GROUP`], [`WHOLE`], [`MEETS`] and [`UNDER`].
pub struct Ties {
    of: Vec<[u8; 256]>,
}

impl Ties {
    pub fn new(style: Style) -> Self {
        let fingers = style == Style::Toon;
        let tie = |own: u8, raw: u8| {
            if own == 0 || raw == 0 {
                return 0;
            }
            let mut tie = 0;
            if group_of(own) == group_of(raw) {
                tie |= GROUP;
            }
            if whole(raw) == own {
                tie |= WHOLE;
            }
            match Meeting::of(own, raw, fingers) {
                Some(Meeting::Side) => tie |= MEETS,
                Some(Meeting::Palm) if raw & TIP_BIT != 0 => tie |= MEETS | UNDER,
                _ => {}
            }
            tie
        };
        let of = (0..=u8::MAX)
            .map(|own| array::from_fn(|raw| tie(own, raw as u8)))
            .collect();
        Self { of }
    }
}

/// How two parts of hands touch.
#[derive(Clone, Copy, PartialEq)]
enum Meeting {
    /// Two groups, or two fingers of one hand.
    Side,
    /// This is palm and the other a finger.
    Palm,
}

impl Meeting {
    /// `fingers` tells whether there are lines within one hand.
    fn of(own: u8, raw: u8, fingers: bool) -> Option<Self> {
        let other = whole(raw);
        if raw == 0 || other == own {
            return None;
        }
        if group_of(own) != group_of(other) {
            return Some(Self::Side);
        }
        if !fingers {
            return None;
        }
        if own & 7 == PALM_PART {
            return Some(Self::Palm);
        }
        (is_finger(own) && is_finger(other)).then_some(Self::Side)
    }
}

/// The line between a part of a hand and what it touches.
#[derive(Clone, Copy)]
struct Seam {
    other: u8,
    meeting: Meeting,
    /// Whether there is a slit of background between them.
    open: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Ours,
    Theirs,
    Neither,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::{Body, PROP_BIT, part_id};

    #[test]
    fn no_line_is_missed_before_the_pixels_are_looked_at() {
        let hands = (0..2).flat_map(|hand| (0..14).map(move |part| part_id(hand, part)));
        let hands = hands.filter(|id| id & 7 <= PALM_PART);
        let props = (0..=Body::Knob as u8).map(|body| PROP_BIT | body);
        let all: Vec<u8> = hands.chain(props).collect();
        let bits = bits();
        for style in Style::ALL {
            let (ties, fingers) = (Ties::new(style), style == Style::Toon);
            let mut lines = 0;
            for own in all.iter().map(|&id| whole(id)) {
                let partners = partners(own, fingers, PROPS | PROPS << NEXT);
                for &other in &all {
                    if ties.of[usize::from(own)][usize::from(other)] & MEETS != 0 {
                        assert_ne!(partners & bits[usize::from(other)], 0, "{own} {other}");
                        lines += 1;
                    }
                }
            }
            assert!(lines > 100, "{lines}");
        }
        // What is only one with itself is passed over.
        let finger = part_id(0, 1);
        assert_eq!(
            partners(finger, true, 0) & bits[usize::from(finger)] & !TIPS,
            0
        );
        assert_eq!(
            partners(finger, true, 0) & bits[usize::from(finger | TIP_BIT)],
            0
        );
    }
}
