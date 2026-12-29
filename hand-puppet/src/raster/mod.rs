//! The renderer: cloth and props as flat colours with depth, then the ink on top. It runs on the
//! processor and leaves premultiplied RGBA, clear where there is no hand.

mod nearby;
mod touching;

use fearless_simd::{Level, Simd, dispatch, f32x4, prelude::*};

use self::nearby::Nearby;
use self::touching::{Ties, bits};
use crate::camera::{Camera, Seen};
use crate::glove::{PALM_PART, Surface, SurfacePoint, TIP};
use crate::ink::{Drawing, LineKind, PropInk, Sample};
use crate::math::{Vec3, lerp, smoothstep};
use crate::style::Style;

pub type Rgb = [f32; 3];

/// Nothing is farther than this from the eye, in metres.
const FAR: f32 = 2.2;
/// A line this much behind what is there is hidden, in metres.
const HIDDEN: f32 = -0.0008;
/// The soft shell under the outline, in outline widths. It closes the outline where a line ends.
const SHELL: f32 = 0.32;
/// Set in the numbers of all parts of hands.
const HAND_BIT: u8 = 64;
/// Set in the numbers of everything that is not a hand.
const PROP_BIT: u8 = 128;
/// What the numbers of the two hands are apart.
const HAND: u8 = 16;
/// Set in the number of a point on the outer half of a finger.
const TIP_BIT: u8 = TIP;
/// How many pixels are filled in at once.
const LANES: usize = 4;
/// How much of a point must be lining to be drawn as lining.
const LINING: f32 = 0.14;

/// The number of a part of hand number `hand`. The order of the bits is what tells hands, outer
/// halves and parts apart; 0 is left for nothing.
pub fn part_id(hand: usize, part: u8) -> u8 {
    HAND_BIT | (hand as u8 * HAND) | part
}

fn is_hand(id: u8) -> bool {
    id & HAND_BIT != 0
}

/// The hand, or the group of props, that something belongs to.
fn group_of(id: u8) -> u8 {
    id / HAND
}

fn is_finger(id: u8) -> bool {
    id & 7 < PALM_PART
}

/// The number without the difference between the halves of a finger.
fn whole(id: u8) -> u8 {
    if is_hand(id) { id & !TIP_BIT } else { id }
}

/// Things that are no hands. Where one touches a hand, or one of the other group, there is a line
/// as between two hands. The groups are the numbers under 16 and those from 16 on. Within a group
/// the toon glove has lines as between the fingers of a hand, which goes by the last three bits: 5
/// is like a palm, and 6 and 7 have no lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Body {
    Wand = 0,
    Decoration = 2,
    Card = 4,
    FlowerEye = 5,
    BackPetal = 6,
    FrontPetal = 7,
    LoosePetal = 8,
    /// A leaf of a flower and the stars of a wand.
    Leaf = 9,
    Vessel = 10,
    Brush = 11,
    Cigar = 12,
    /// The rim of a plate and the plate of a switch.
    Rim = 20,
    /// The middle of a plate and the slot of a switch.
    Plate = 21,
    /// The white of an egg and the lever of a switch.
    White = 22,
    Yolk = 23,
    /// A grain of salt and the box of a button.
    Grain = 24,
    Heart = 25,
    /// A carrot and the cap of a button.
    Carrot = 26,
    /// The leaves of a carrot and the lamp of a button.
    Leaves = 27,
    /// The socket of a lamp and a pearl.
    Socket = 28,
    Glass = 29,
    Knob = 30,
}

/// The colours of the glove.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub cloth: Rgb,
    pub lining: Rgb,
    pub ink: Rgb,
    pub seam: Rgb,
}

/// A flat triangle of a prop, in the picture.
#[derive(Clone, Copy, Debug)]
pub struct Facet {
    pub corners: [Seen; 3],
    pub color: Rgb,
    pub body: Body,
}

/// The picture of a frame and what the ink needs to know about it.
pub struct Picture {
    style: Style,
    pub width: usize,
    pub height: usize,
    /// One over the distance from the eye, 0 where there is nothing. There are [`LANES`] more than
    /// pixels.
    nearness: Vec<f32>,
    /// 0 for nothing, [`part_id`] for a hand, [`PROP_BIT`] and a [`Body`] for a prop.
    owner: Vec<u8>,
    pixels: Vec<[u8; 4]>,
    shown: Vec<Shown>,
    spots: Vec<Vertex>,
    /// Where the hands are.
    hands: Vec<Area>,
    /// Where the props are.
    props: Option<Area>,
    /// The bodies that were drawn, a bit for each, in the two groups there are.
    bodies: [u16; 2],
    nearby: Nearby,
    /// The bits of all numbers in `owner` in `nearby`.
    bits: [u16; 256],
    ties: Ties,
    level: Level,
}

/// What the size of a part is a multiple of, in pixels. Pictures of a hand that moves then have few
/// sizes, and the one who shows them can use the same memory again.
const GRAIN: usize = 32;

/// A part of the picture, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
}

/// A part of the picture: the first and one past the last column and row.
#[derive(Clone, Copy, Debug, Default)]
struct Area {
    from: [usize; 2],
    to: [usize; 2],
}

impl Area {
    /// The part of a picture of this size that the corners span, with `rim` pixels round it.
    fn round(corners: impl Iterator<Item = [f32; 2]>, rim: f32, size: [usize; 2]) -> Self {
        let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in corners {
            for k in 0..2 {
                low[k] = low[k].min(p[k]);
                high[k] = high[k].max(p[k]);
            }
        }
        let mut out = Self::default();
        for k in 0..2 {
            out.from[k] = ((low[k] - rim).max(0.0) as usize).min(size[k]);
            out.to[k] = ((high[k] + rim).max(0.0).ceil() as usize).min(size[k]);
        }
        out
    }

    /// Everything between the two and in them.
    fn with(&self, o: &Self) -> Self {
        let mut out = *self;
        for k in 0..2 {
            out.from[k] = self.from[k].min(o.from[k]);
            out.to[k] = self.to[k].max(o.to[k]);
        }
        out
    }
}

/// A point of the cloth in the picture, in pixels from the top left, and one over its distance.
#[derive(Clone, Copy)]
struct Vertex {
    at: [f32; 2],
    near: f32,
}

/// A sample of a line after what hides it has been taken into account.
#[derive(Clone, Copy, Default)]
struct Shown {
    half: f32,
    alpha: f32,
    grey: f32,
}

fn bytes(color: Rgb, alpha: f32) -> [u8; 4] {
    let byte = |v: f32| (v * alpha * 255.0 + 0.5) as u8;
    [byte(color[0]), byte(color[1]), byte(color[2]), byte(1.0)]
}

fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

/// The pixels of a triangle whose middles are inside it. An edge two triangles share belongs to
/// one.
struct Coverage {
    from: [i32; 2],
    to: [i32; 2],
    /// The share of each corner at a pixel: `base + x * dx + y * dy`.
    base: [f32; 3],
    dx: [f32; 3],
    dy: [f32; 3],
    /// Whether the edge across from a corner owns the points exactly on it.
    keeps: [bool; 3],
    /// Whether the corners go round clockwise in the picture as shown, `y` down.
    clockwise: bool,
}

impl Coverage {
    /// `corners` in pixels from the top left.
    #[inline(always)]
    fn new(corners: [[f32; 2]; 3], width: usize, height: usize) -> Option<Self> {
        let [a, b, c] = corners;
        let bound = |k: usize, limit: usize| {
            let low = a[k].min(b[k]).min(c[k]);
            let high = a[k].max(b[k]).max(c[k]);
            let from = (low - 0.5).ceil().max(0.0) as i32;
            let to = (high - 0.5).floor().min(limit as f32 - 1.0) as i32;
            (from, to)
        };
        let ((x0, x1), (y0, y1)) = (bound(0, width), bound(1, height));
        // Most triangles of a glove have no middle of a pixel in them.
        if x0 > x1 || y0 > y1 {
            return None;
        }
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 || !area.is_finite() {
            return None;
        }
        let mut out = Self {
            from: [x0, y0],
            to: [x1, y1],
            base: [0.0; 3],
            dx: [0.0; 3],
            dy: [0.0; 3],
            keeps: [false; 3],
            clockwise: area > 0.0,
        };
        for (k, (p, q)) in [(b, c), (c, a), (a, b)].into_iter().enumerate() {
            let (ex, ey) = (q[0] - p[0], q[1] - p[1]);
            out.dx[k] = -ey / area;
            out.dy[k] = ex / area;
            let (x, y) = (x0 as f32 + 0.5 - p[0], y0 as f32 + 0.5 - p[1]);
            out.base[k] = x * out.dx[k] + y * out.dy[k];
            // The share grows to the right, or straight down: a left or a top edge.
            out.keeps[k] = out.dx[k] > 0.0 || (out.dx[k] == 0.0 && out.dy[k] > 0.0);
        }
        Some(out)
    }

    /// Paints the pixels where nothing in `nearness` is nearer, and puts them there. `near` is how
    /// near the corners are, and a row has `width` pixels. The painter gets a pixel and the shares.
    #[inline(always)]
    fn fill<S: Simd>(
        &self,
        simd: S,
        near: [f32; 3],
        nearness: &mut [f32],
        width: usize,
        mut paint: impl FnMut(usize, [f32; 3]),
    ) {
        let ramp = f32x4::simd_from(simd, [0.0, 1.0, 2.0, 3.0]);
        let splat = |v: f32| f32x4::splat(simd, v);
        // On an edge that a triangle does not own the share must be more than 0.
        let least = |keeps: bool| splat(if keeps { 0.0 } else { f32::MIN_POSITIVE });
        let least = [
            least(self.keeps[0]),
            least(self.keeps[1]),
            least(self.keeps[2]),
        ];
        let ramps = [
            ramp * splat(self.dx[0]),
            ramp * splat(self.dx[1]),
            ramp * splat(self.dx[2]),
        ];
        let near = [splat(near[0]), splat(near[1]), splat(near[2])];
        let (x0, x1) = (self.from[0] as usize, self.to[0] as usize);
        let mut row = self.base;
        for y in self.from[1] as usize..=self.to[1] as usize {
            let mut w = row;
            for x in (x0..=x1).step_by(LANES) {
                let a = splat(w[0]) + ramps[0];
                let b = splat(w[1]) + ramps[1];
                let c = splat(w[2]) + ramps[2];
                let inside = a.simd_ge(least[0]) & b.simd_ge(least[1]) & c.simd_ge(least[2]);
                let i = y * width + x;
                let there = &mut nearness[i..i + LANES];
                let old = f32x4::from_slice(simd, there);
                let new = a * near[0] + b * near[1] + c * near[2];
                let left = (1u64 << (x1 + 1 - x).min(LANES)) - 1;
                let mut painted = (inside & new.simd_ge(old)).to_bitmask() & left;
                if painted != 0 {
                    let new: [f32; LANES] = new.into();
                    while painted != 0 {
                        let k = painted.trailing_zeros() as usize;
                        painted &= painted - 1;
                        there[k] = new[k];
                        let k32 = k as f32;
                        let share = |n: usize| w[n] + k32 * self.dx[n];
                        paint(i + k, [share(0), share(1), share(2)]);
                    }
                }
                w[0] += self.dx[0] * LANES as f32;
                w[1] += self.dx[1] * LANES as f32;
                w[2] += self.dx[2] * LANES as f32;
            }
            row[0] += self.dy[0];
            row[1] += self.dy[1];
            row[2] += self.dy[2];
        }
    }

    fn each(&self, mut paint: impl FnMut(usize, usize, [f32; 3])) {
        let mut row = self.base;
        for y in self.from[1]..=self.to[1] {
            let mut w = row;
            for x in self.from[0]..=self.to[0] {
                let inside = (w[0] > 0.0 || (w[0] == 0.0 && self.keeps[0]))
                    && (w[1] > 0.0 || (w[1] == 0.0 && self.keeps[1]))
                    && (w[2] > 0.0 || (w[2] == 0.0 && self.keeps[2]));
                if inside {
                    paint(x as usize, y as usize, w);
                }
                w[0] += self.dx[0];
                w[1] += self.dx[1];
                w[2] += self.dx[2];
            }
            row[0] += self.dy[0];
            row[1] += self.dy[1];
            row[2] += self.dy[2];
        }
    }
}

fn weigh(shares: [f32; 3], values: [f32; 3]) -> f32 {
    shares[0] * values[0] + shares[1] * values[1] + shares[2] * values[2]
}

impl Picture {
    /// `style` is the glove of the hands in it.
    pub fn new(style: Style, width: usize, height: usize) -> Self {
        let mut out = Self {
            style,
            width: 0,
            height: 0,
            nearness: Vec::new(),
            owner: Vec::new(),
            pixels: Vec::new(),
            shown: Vec::new(),
            spots: Vec::new(),
            hands: Vec::new(),
            props: None,
            bodies: [0; 2],
            nearby: Nearby::default(),
            bits: bits(),
            ties: Ties::new(style),
            level: Level::new(),
        };
        out.clear(width, height);
        out
    }

    /// Premultiplied RGBA, row by row from the top.
    pub fn pixels(&self) -> &[[u8; 4]] {
        &self.pixels
    }

    /// The part of the picture that has something in it. Its size is a multiple of [`GRAIN`] where
    /// the picture has room for that.
    pub fn filled(&self) -> Part {
        let (mut left, mut right) = (self.width, 0);
        let (mut top, mut bottom) = (self.height, 0);
        for (y, row) in self.pixels.chunks_exact(self.width).enumerate() {
            let seen = |p: &[u8; 4]| p[3] != 0;
            let Some(first) = row.iter().position(seen) else {
                continue;
            };
            let last = row.iter().rposition(seen).unwrap_or(first);
            left = left.min(first);
            right = right.max(last + 1);
            top = top.min(y);
            bottom = y + 1;
        }
        if right <= left {
            return Part::default();
        }
        let fit = |from: usize, to: usize, room: usize| {
            let size = (to - from).next_multiple_of(GRAIN).min(room);
            (from.min(room - size), size)
        };
        let (left, width) = fit(left, right, self.width);
        let (top, height) = fit(top, bottom, self.height);
        Part {
            left,
            top,
            width,
            height,
        }
    }

    /// The rows of `part`, from the top.
    pub fn rows(&self, part: Part) -> impl Iterator<Item = &[[u8; 4]]> {
        let rows = self.pixels.chunks_exact(self.width);
        rows.skip(part.top)
            .take(part.height)
            .map(move |row| &row[part.left..part.left + part.width])
    }

    /// Lets the lowest `rows` get fainter towards the edge, so that nothing ends at a straight
    /// line.
    pub fn fade_below(&mut self, rows: usize) {
        let rows = rows.min(self.height);
        let lowest = self.pixels.chunks_exact_mut(self.width).rev();
        for (i, row) in lowest.take(rows).enumerate() {
            let part = (i * 256 / rows) as u16;
            for c in row.iter_mut().flatten() {
                *c = ((u16::from(*c) * part) >> 8) as u8;
            }
        }
    }

    pub fn clear(&mut self, width: usize, height: usize) {
        (self.width, self.height) = (width, height);
        let n = width * height;
        self.nearness.clear();
        self.nearness.resize(n + LANES, 0.0);
        self.owner.clear();
        self.owner.resize(n, 0);
        self.pixels.clear();
        self.pixels.resize(n, [0; 4]);
        self.hands.clear();
        self.props = None;
        self.bodies = [0; 2];
    }

    fn corner(&self, p: Seen) -> [f32; 2] {
        [
            p.x + self.width as f32 / 2.0,
            self.height as f32 / 2.0 - p.y,
        ]
    }

    /// Fill in hand number `hand`. `mirror` is -1 when the cloth is mirrored, which turns its
    /// triangles round.
    pub fn cloth(
        &mut self,
        surface: &Surface,
        cloth: &[SurfacePoint],
        camera: &Camera,
        hand: usize,
        mirror: f32,
        palette: &Palette,
    ) {
        let level = self.level;
        dispatch!(level, simd => self.cloth_simd(simd, surface, cloth, camera, hand, mirror, palette));
    }

    #[inline(always)]
    #[expect(
        clippy::too_many_arguments,
        reason = "those of `cloth` and the processor's"
    )]
    fn cloth_simd<S: Simd>(
        &mut self,
        simd: S,
        surface: &Surface,
        cloth: &[SurfacePoint],
        camera: &Camera,
        hand: usize,
        mirror: f32,
        palette: &Palette,
    ) {
        let mirrored = mirror < 0.0;
        let toon = self.style == Style::Toon;
        let mut spots = std::mem::take(&mut self.spots);
        spots.clear();
        spots.extend(cloth.iter().map(|p| {
            let seen = camera.see(p.at);
            Vertex {
                at: self.corner(seen),
                near: 1.0 / seen.depth,
            }
        }));
        let size = [self.width, self.height];
        self.hands
            .push(Area::round(spots.iter().map(|p| p.at), 2.0, size));
        let (white, grey) = (bytes(palette.cloth, 1.0), bytes(palette.lining, 1.0));
        for corners in &surface.triangles {
            let &[a, b, c] = corners;
            let [a, b, c] = [usize::from(a), usize::from(b), usize::from(c)];
            let [p, q, r] = [spots[a], spots[b], spots[c]];
            let Some(cover) = Coverage::new([p.at, q.at, r.at], self.width, self.height) else {
                continue;
            };
            let front = cover.clockwise == mirrored;
            // The far side of a finger always has its near side in front. The hand can be looked
            // into.
            if !front && [a, b, c].iter().all(|&i| surface.part[i] < PALM_PART) {
                continue;
            }
            let near = [p.near, q.near, r.near];
            let lining = [surface.lining[a], surface.lining[b], surface.lining[c]];
            let owner = part_id(hand, surface.touching[c]);
            // The toon glove is not grey on the inside, only down in the cuff.
            let edged = (front || toon) && lining.iter().any(|&l| l > 0.0);
            let slope = |d: [f32; 3]| weigh(d, lining).abs();
            let soft = if edged {
                (slope(cover.dx) + slope(cover.dy)) * 0.7
            } else {
                0.0
            };
            let width = self.width;
            let (depths, pixels, owners) = (&mut self.nearness, &mut self.pixels, &mut self.owner);
            cover.fill(simd, near, depths, width, |i, w| {
                owners[i] = owner;
                pixels[i] = if !front && !toon {
                    grey
                } else if edged {
                    let t = smoothstep(LINING - soft, LINING + soft, weigh(w, lining));
                    bytes(blend(palette.cloth, palette.lining, t), 1.0)
                } else {
                    white
                };
            });
        }
        self.spots = spots;
    }

    /// Fills in the triangles of props.
    pub fn facets(&mut self, facets: &[Facet]) {
        let level = self.level;
        dispatch!(level, simd => for facet in facets {
            self.facet(simd, facet);
        });
    }

    #[inline(always)]
    fn facet<S: Simd>(&mut self, simd: S, facet: &Facet) {
        let at = facet.corners.map(|p| self.corner(p));
        let Some(cover) = Coverage::new(at, self.width, self.height) else {
            return;
        };
        let area = Area::round(at.into_iter(), 2.0, [self.width, self.height]);
        self.props = Some(self.props.map_or(area, |props| props.with(&area)));
        let near = facet.corners.map(|p| 1.0 / p.depth);
        let color = bytes(facet.color, 1.0);
        let owner = PROP_BIT | facet.body as u8;
        self.bodies[usize::from(facet.body as u8 / HAND)] |= 1 << (facet.body as u8 % HAND);
        let (owners, pixels) = (&mut self.owner, &mut self.pixels);
        cover.fill(simd, near, &mut self.nearness, self.width, |i, _| {
            owners[i] = owner;
            pixels[i] = color;
        });
    }

    /// The soft shell round the hands, under the outline. The toon glove has none.
    pub fn shell(&mut self, camera: &Camera, palette: &Palette) {
        let shell = bytes(palette.ink, 1.0);
        let alpha = (camera.line * SHELL).min(1.0);
        let ink = shell.map(|v| (f32::from(v) * alpha + 0.5) as u8);
        let (w, h) = (self.width, self.height);
        for area in &self.hands {
            for (y, x) in (area.from[1]..area.to[1])
                .flat_map(|y| (area.from[0]..area.to[0]).map(move |x| (y, x)))
            {
                let i = y * w + x;
                if self.owner[i] != 0 {
                    continue;
                }
                let beside = (x > 0 && is_hand(self.owner[i - 1]))
                    || (x + 1 < w && is_hand(self.owner[i + 1]))
                    || (y > 0 && is_hand(self.owner[i - w]))
                    || (y + 1 < h && is_hand(self.owner[i + w]));
                if beside {
                    self.pixels[i] = ink;
                }
            }
        }
    }

    fn depth(&self, i: usize) -> f32 {
        let near = self.nearness[i];
        if near > 0.0 { 1.0 / near } else { FAR }
    }

    /// The pixel a point of the picture falls on, or the nearest at the rim.
    fn pixel(&self, x: f32, y: f32) -> usize {
        let column = (x + self.width as f32 / 2.0).clamp(0.0, self.width as f32 - 1.0);
        let row = (self.height as f32 / 2.0 - y).clamp(0.0, self.height as f32 - 1.0);
        row as usize * self.width + column as usize
    }

    /// How far in front of what is there the probe of a sample is, in metres; below 0 it is hidden.
    fn clearance(&self, s: &Sample) -> f32 {
        let [x, y, depth] = s.probe;
        self.depth(self.pixel(x, y)) - depth
    }

    /// Draw all lines over what is there.
    pub fn ink(&mut self, drawing: &Drawing, line: f32, palette: &Palette) {
        let samples = &drawing.samples;
        let mut shown = std::mem::take(&mut self.shown);
        shown.clear();
        shown.extend((0..samples.len()).map(|i| self.show(samples, i, line)));
        for i in 1..samples.len() {
            if !samples[i].starts {
                self.segment(
                    [&samples[i - 1], &samples[i]],
                    [shown[i - 1], shown[i]],
                    palette,
                );
            }
        }
        self.shown = shown;
    }

    fn show(&self, samples: &[Sample], i: usize, line: f32) -> Shown {
        let s = &samples[i];
        let m = self.clearance(s);
        let visible = match s.kind {
            LineKind::Outline { .. } => smoothstep(-0.0014, 0.0002, m),
            LineKind::Seam | LineKind::Stitch(_) => smoothstep(-0.0016, -0.0006, m),
            LineKind::Crease => smoothstep(-0.0022, -0.0010, m),
            LineKind::Fold | LineKind::Stroke => smoothstep(-0.0050, -0.0032, m),
            LineKind::Groove => smoothstep(-0.0064, -0.0048, m),
            LineKind::Prop(_) => 1.0,
        };
        let LineKind::Outline { mound, part } = s.kind else {
            let half = s.half * visible;
            return Shown {
                half,
                alpha: s.alpha * (half * 2.5).min(1.0),
                grey: 0.0,
            };
        };
        let mut visible = visible;
        if m >= HIDDEN && !s.joined {
            let (before, after) = (
                self.look(samples, i, -1, m, line),
                self.look(samples, i, 1, m, line),
            );
            if before.hidden || after.hidden {
                visible *= smoothstep(1.0, 2.6, before.far + after.far);
            }
            // On another finger it goes on until the two touch, where the seam takes over.
            let pressed = self.lies_on_finger(s, part);
            for side in [before, after] {
                if side.hidden && !pressed {
                    visible *= lerp(1.0, smoothstep(-0.25, 3.0, side.far), side.gently);
                }
            }
        }
        // The farther behind the line the next thing is, the heavier the line.
        let half = s.half * visible * lerp(0.80, 1.0, smoothstep(0.003, 0.040, m));
        let grey = smoothstep(0.15, 0.75, mound) * (1.0 - smoothstep(0.016, 0.034, m));
        Shown {
            half: lerp(half, half.min((line * 0.2).max(0.4)), grey),
            alpha: s.alpha * (s.half * visible * 2.5).min(1.0),
            grey,
        }
    }

    /// Whether the outline of `part` runs over another finger of the same hand, or over a prop.
    fn lies_on_finger(&self, s: &Sample, part: u8) -> bool {
        if self.style == Style::Dress || part == 0 {
            return false;
        }
        let under = self.owner[self.pixel(s.probe[0], s.probe[1])];
        if !is_hand(under) {
            return under != 0;
        }
        let under = whole(under);
        group_of(under) == group_of(part) && under != part && is_finger(under) && is_finger(part)
    }

    /// Look along a line from sample `from` for where it goes behind something.
    fn look(&self, samples: &[Sample], from: usize, way: isize, m: f32, line: f32) -> Ahead {
        const STEPS: usize = 13;
        let clear = |far| Ahead {
            far,
            hidden: false,
            gently: 0.0,
        };
        if way < 0 && samples[from].starts {
            return clear(0.0);
        }
        let (mut at, mut last, mut far) = (from, m, 0.0);
        for _ in 0..STEPS {
            let Some(next) = at.checked_add_signed(way).filter(|&n| n < samples.len()) else {
                return clear(far);
            };
            let s = &samples[next];
            if way > 0 && s.starts {
                return clear(far);
            }
            let m = self.clearance(s);
            let a = &samples[at];
            let (dx, dy) = (s.probe[0] - a.probe[0], s.probe[1] - a.probe[1]);
            let step = (dx * dx + dy * dy).sqrt() / line;
            if m < HIDDEN {
                let drop = last - m;
                return Ahead {
                    far: far + step * ((last - HIDDEN) / drop.max(1e-6)).clamp(0.0, 1.0),
                    hidden: true,
                    gently: 1.0 - smoothstep(0.0045, 0.0085, drop),
                };
            }
            far += step;
            (at, last) = (next, m);
            if way < 0 && s.starts {
                return clear(far);
            }
        }
        clear(9.0)
    }

    /// The part of a line between two samples.
    fn segment(&mut self, samples: [&Sample; 2], shown: [Shown; 2], palette: &Palette) {
        if shown[0].half <= 0.0 && shown[1].half <= 0.0 {
            return;
        }
        let corners = [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0)].map(|(n, side)| {
            let s: &Sample = samples[n];
            let e = (s.half + 1.0) * side;
            Corner {
                at: self.corner(Seen {
                    x: s.x + s.across[0] * e,
                    y: s.y + s.across[1] * e,
                    depth: s.depth,
                }),
                off: e,
                depth: s.depth,
                shown: shown[n],
                stitch: if let LineKind::Stitch(n) = s.kind {
                    n
                } else {
                    0.0
                },
            }
        });
        for [a, b, c] in [[0, 1, 2], [2, 1, 3]] {
            self.line_triangle(
                [&corners[a], &corners[b], &corners[c]],
                samples[1].kind,
                palette,
            );
        }
    }

    fn line_triangle(&mut self, corners: [&Corner; 3], kind: LineKind, palette: &Palette) {
        let Some(cover) = Coverage::new(corners.map(|c| c.at), self.width, self.height) else {
            return;
        };
        let off = corners.map(|c| c.off);
        let half = corners.map(|c| c.shown.half);
        let alpha = corners.map(|c| c.shown.alpha);
        let depth = corners.map(|c| c.depth);
        let grey = corners.map(|c| c.shown.grey);
        let stitch = corners.map(|c| c.stitch);
        let pace = weigh(cover.dx, stitch).abs() + weigh(cover.dy, stitch).abs();
        let width = self.width;
        cover.each(|x, y, w| {
            let mut a =
                (weigh(w, half) - weigh(w, off).abs() + 0.5).clamp(0.0, 1.0) * weigh(w, alpha);
            if a <= 0.003 {
                return;
            }
            let i = y * width + x;
            let m = self.depth(i) - weigh(w, depth);
            a *= match kind {
                LineKind::Prop(_) => smoothstep(-0.0014, -0.0004, m),
                LineKind::Outline { .. } => smoothstep(-0.0017, -0.0009, m),
                LineKind::Seam | LineKind::Stitch(_) => smoothstep(-0.0011, -0.0004, m),
                LineKind::Crease => smoothstep(-0.0022, -0.0012, m),
                LineKind::Fold | LineKind::Stroke => smoothstep(-0.0050, -0.0036, m),
                LineKind::Groove => smoothstep(-0.0064, -0.0052, m),
            };
            if let LineKind::Stitch(_) = kind {
                let from = (weigh(w, stitch).rem_euclid(1.0) - 0.5).abs();
                let thread = smoothstep(0.37 + pace, 0.37 - pace, from);
                a *= lerp(thread, 0.74, smoothstep(0.22, 0.5, pace));
            }
            let color = match kind {
                LineKind::Outline { .. } => blend(palette.ink, palette.seam, weigh(w, grey)),
                LineKind::Seam | LineKind::Stitch(_) | LineKind::Prop(PropInk::Grey) => {
                    palette.seam
                }
                LineKind::Prop(PropInk::Paper) => palette.cloth,
                LineKind::Prop(PropInk::Tint(tint)) => tint,
                LineKind::Crease
                | LineKind::Fold
                | LineKind::Stroke
                | LineKind::Groove
                | LineKind::Prop(PropInk::Ink) => palette.ink,
            };
            self.over(i, color, a);
        });
    }

    fn over(&mut self, i: usize, color: Rgb, alpha: f32) {
        let under = self.pixels[i];
        let top = [color[0], color[1], color[2], 1.0];
        self.pixels[i] = std::array::from_fn(|k| {
            (top[k] * alpha * 255.0 + f32::from(under[k]) * (1.0 - alpha) + 0.5) as u8
        });
    }
}

/// What lies ahead on a line: how far it goes on in outline widths, whether it goes behind
/// something there, and how gently.
#[derive(Clone, Copy)]
struct Ahead {
    far: f32,
    hidden: bool,
    gently: f32,
}

struct Corner {
    at: [f32; 2],
    /// How far off the middle of the line, in pixels.
    off: f32,
    depth: f32,
    shown: Shown,
    stitch: f32,
}

/// A triangle in the world, in the picture.
pub fn facet(corners: [Vec3; 3], color: Rgb, body: Body, camera: &Camera) -> Facet {
    Facet {
        corners: corners.map(|p| camera.see(p)),
        color,
        body,
    }
}
