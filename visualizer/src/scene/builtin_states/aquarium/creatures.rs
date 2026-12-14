//! Fish, jellyfish, and special creature procedural sprite generators for the
//! Aquarium built-in visualizer scene.
//!
//! Ported 1:1 from `e3_fish.js`. All generators are pure, deterministic, and
//! stateless (sprite caching lives in `AquariumState`).

#![allow(dead_code)]

use std::f64::consts::{PI, TAU};

use super::core::{
    GradId, JellyKind, Rng, ShadeOpts, Spr, bayer, bez, clamp, flip_spr, hash2, hex, hsl, in_poly,
    lerp, mask_disc, mask_line, mixc, outline_spr, pk, ramp, seg_d, shade_mask, ss_mask, sstep,
    unpk, vn2,
};

// ---------------------------------------------------------------------------
// Shared creature shading & edge treatment
// ---------------------------------------------------------------------------

const SHADE_LV: [f64; 5] = [0.16, 0.34, 0.55, 0.74, 0.9];

#[inline]
fn js_round(x: f64) -> i32 {
    (x + 0.5).floor() as i32
}

/// Top-lit hue-shifted shading helper (`shadeC` in `e3_fish.js`).
#[inline]
pub fn shade_c(c: u32, l: f64) -> u32 {
    let (r, g, b) = unpk(c);
    let rf = f64::from(r);
    let gf = f64::from(g);
    let bf = f64::from(b);
    if l < 0.55 {
        let k = (0.55 - l) / 0.55;
        pk(
            lerp(rf, rf * 0.38 + 14.0, k) as i32,
            lerp(gf, gf * 0.42 + 14.0, k) as i32,
            lerp(bf, bf * 0.5 + 44.0, k) as i32,
        )
    } else {
        let k = (l - 0.55) / 0.45;
        pk(
            lerp(rf, rf + (255.0 - rf) * 0.5, k) as i32,
            lerp(gf, gf + (250.0 - gf) * 0.48, k) as i32,
            lerp(bf, bf + (226.0 - bf) * 0.42, k) as i32,
        )
    }
}

/// Quantize luminance to 5 stepped levels with optional 4x4 Bayer dithering
/// (`quantL` in `e3_fish.js`).
#[inline]
pub fn quant_l(mut l: f64, x: usize, y: usize, dither: bool) -> f64 {
    if dither {
        l += (bayer(x, y) - 0.5) * 0.16;
    }
    let mut best = 0usize;
    let mut bd = 9.0;
    for (i, &lv) in SHADE_LV.iter().enumerate() {
        let d = (lv - l).abs();
        if d < bd {
            bd = d;
            best = i;
        }
    }
    SHADE_LV[best]
}

/// Soft painted selective-outline rim shading with 1px padding (`selout` in `e3_fish.js`).
pub fn selout(s: &Spr) -> Spr {
    let w = s.w + 2;
    let h = s.h + 2;
    let mut o = Spr::new(w, h);
    o.ax = s.ax + 1;
    o.ay = s.ay + 1;
    let mut o_lit = vec![0u8; w * h];
    let mut o_fa = vec![0u8; w * h];
    for y in 0..s.h {
        for x in 0..s.w {
            let i = (y + 1) * w + x + 1;
            let j = y * s.w + x;
            o.px[i] = s.px[j];
            if let Some(src_lit) = &s.lit {
                o_lit[i] = src_lit[j];
            }
            if let Some(src_fa) = &s.fa {
                o_fa[i] = src_fa[j];
            }
        }
    }
    let src = o.px.clone();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let c = src[i];
            if c == 0 || o_lit[i] > 120 {
                continue;
            }
            let up = src[i - w] == 0;
            let dn = src[i + w] == 0;
            let lf = src[i - 1] == 0;
            let rt = src[i + 1] == 0;
            if !(up || dn || lf || rt) {
                continue;
            }
            let k = if dn {
                0.72
            } else if up {
                0.92
            } else {
                0.84
            };
            let (r, g, b) = unpk(c);
            let kb = (k + 0.06_f64).min(1.0);
            o.px[i] = pk(
                (f64::from(r) * k) as i32,
                (f64::from(g) * k) as i32,
                (f64::from(b) * kb) as i32,
            );
        }
    }
    o.lit = Some(o_lit);
    o.fa = Some(o_fa);
    o.lights = s
        .lights
        .iter()
        .map(|l| {
            let mut nl = *l;
            nl.x += 1.0;
            nl.y += 1.0;
            nl
        })
        .collect();
    if let Some(cy) = s.cy {
        o.cy = Some(cy + 1);
    }
    o
}

/// Mirror every animation frame horizontally while preserving `cy` (`flipAll` in `e3_fish.js`).
pub fn flip_all(frames: &[Spr]) -> Vec<Spr> {
    frames
        .iter()
        .map(|f| {
            let mut l = flip_spr(f);
            l.cy = f.cy;
            l
        })
        .collect()
}

/// Keep only the 8-connected component containing `(sx, sy)` (`keepConnected` in `e3_fish.js`).
pub fn keep_connected(s: &mut Spr, sx: usize, sy: usize) {
    let w = s.w;
    let h = s.h;
    if w == 0 || h == 0 {
        return;
    }
    let sx = sx.min(w - 1);
    let sy = sy.min(h - 1);
    let mut seen = vec![0u8; w * h];
    let mut start = sy * w + sx;
    if s.px[start] == 0 {
        let mut found = None;
        for (i, &p) in s.px.iter().enumerate() {
            if p != 0 {
                found = Some(i);
                break;
            }
        }
        match found {
            Some(i) => start = i,
            None => return,
        }
    }
    let mut st = vec![start];
    seen[start] = 1;
    let wi = w as i32;
    let hi = h as i32;
    while let Some(i) = st.pop() {
        let x = (i % w) as i32;
        let y = (i / w) as i32;
        for (dx, dy) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
        ] {
            let xx = x + dx;
            let yy = y + dy;
            if xx < 0 || yy < 0 || xx >= wi || yy >= hi {
                continue;
            }
            let j = (yy as usize) * w + (xx as usize);
            if seen[j] == 0 && s.px[j] != 0 {
                seen[j] = 1;
                st.push(j);
            }
        }
    }
    for i in 0..w * h {
        if s.px[i] != 0 && seen[i] == 0 {
            s.px[i] = 0;
            if let Some(lit) = &mut s.lit {
                lit[i] = 0;
            }
            if let Some(fa) = &mut s.fa {
                fa[i] = 0;
            }
        }
    }
}

/// Paint a part-ID mask into a sprite with optional emissive channel (`paintMask` in `e3_fish.js`).
pub fn paint_mask<F: Fn(u8, usize, usize) -> Option<(u32, u8)>>(
    w: usize,
    h: usize,
    m: &[u8],
    color_at: F,
) -> Spr {
    let mut s = Spr::new(w, h);
    let mut lit = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let id = m[i];
            if id == 0 {
                continue;
            }
            if let Some((col, lv)) = color_at(id, x, y) {
                s.px[i] = col;
                if lv != 0 {
                    lit[i] = lv;
                }
            }
        }
    }
    s.lit = Some(lit);
    s
}

// ---------------------------------------------------------------------------
// Public species & creature contracts
// ---------------------------------------------------------------------------

/// The 28 named fish species in exact `SPECIES` table order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SpeciesId {
    Clown = 0,
    Tang = 1,
    Emperor = 2,
    Butterfly = 3,
    Lion = 4,
    Squirrel = 5,
    Cardinal = 6,
    Chromis = 7,
    Sardine = 8,
    Yellowtail = 9,
    Barracuda = 10,
    Snapper = 11,
    Trigger = 12,
    Parrot = 13,
    Koi = 14,
    Goldfish = 15,
    Tetra = 16,
    Grouper = 17,
    Lantern = 18,
    Glowfin = 19,
    Puffer = 20,
    Moray = 21,
    Tuna = 22,
    Humphead = 23,
    Anthias = 24,
    Cowfish = 25,
    Bream = 26,
    Shark = 27,
}

impl SpeciesId {
    pub const COUNT: usize = 28;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Clown,
        Self::Tang,
        Self::Emperor,
        Self::Butterfly,
        Self::Lion,
        Self::Squirrel,
        Self::Cardinal,
        Self::Chromis,
        Self::Sardine,
        Self::Yellowtail,
        Self::Barracuda,
        Self::Snapper,
        Self::Trigger,
        Self::Parrot,
        Self::Koi,
        Self::Goldfish,
        Self::Tetra,
        Self::Grouper,
        Self::Lantern,
        Self::Glowfin,
        Self::Puffer,
        Self::Moray,
        Self::Tuna,
        Self::Humphead,
        Self::Anthias,
        Self::Cowfish,
        Self::Bream,
        Self::Shark,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clown => "clown",
            Self::Tang => "tang",
            Self::Emperor => "emperor",
            Self::Butterfly => "butterfly",
            Self::Lion => "lion",
            Self::Squirrel => "squirrel",
            Self::Cardinal => "cardinal",
            Self::Chromis => "chromis",
            Self::Sardine => "sardine",
            Self::Yellowtail => "yellowtail",
            Self::Barracuda => "barracuda",
            Self::Snapper => "snapper",
            Self::Trigger => "trigger",
            Self::Parrot => "parrot",
            Self::Koi => "koi",
            Self::Goldfish => "goldfish",
            Self::Tetra => "tetra",
            Self::Grouper => "grouper",
            Self::Lantern => "lantern",
            Self::Glowfin => "glowfin",
            Self::Puffer => "puffer",
            Self::Moray => "moray",
            Self::Tuna => "tuna",
            Self::Humphead => "humphead",
            Self::Anthias => "anthias",
            Self::Cowfish => "cowfish",
            Self::Bream => "bream",
            Self::Shark => "shark",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.as_str() == s)
    }
}

/// Morphological override kind for specialized fish anatomy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FishKind {
    Normal,
    Lion,
    Barra,
    Eel,
    Shark,
    Angler,
}

/// Caudal fin shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TailKind {
    Round,
    Trunc,
    Fork,
    Lunate,
    Shark,
    None,
}

/// Dorsal / anal fin silhouette style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FinStyle {
    Soft,
    Spiny,
    Tri,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TailSpec {
    pub kind: TailKind,
    pub len_share: f64,
    pub height_ratio: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FinSpec {
    pub t0: f64,
    pub t1: f64,
    pub height_ratio: f64,
    pub style: FinStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FishColors {
    pub back: u32,
    pub flank: u32,
    pub belly: u32,
    pub fin: u32,
    pub edge: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowSpec {
    pub color: u32,
    pub r: f64,
    pub i: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FishRegion {
    Body,
    Tail,
    Dorsal,
    Anal,
    Pect,
    Pelvic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatHit {
    pub color: u32,
    pub lit: bool,
}

impl PatHit {
    #[inline]
    const fn solid(color: u32) -> Self {
        Self { color, lit: false }
    }

    #[inline]
    const fn glow(color: u32) -> Self {
        Self { color, lit: true }
    }
}

/// The 13 procedural pattern archetypes in `GEN_PATS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GenPatKind {
    Plain,
    Bands,
    Stripe,
    Spots,
    Saddle,
    Split,
    Tailspot,
    Mask,
    Dots,
    Zebra,
    Blotch,
    Faded,
    Twin,
}

/// Parameters captured when generating a procedural species via [`gen_species`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GenPatParams {
    pub pat: GenPatKind,
    pub pc: u32,
    pub tail_c: Option<u32>,
    pub n_bands: i32,
    pub band_w: f64,
    pub stripe_v: f64,
    pub pseed: u32,
    pub glow: bool,
}

/// Pattern evaluator descriptor for a [`SpeciesSpec`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpeciesPat {
    None,
    Named(SpeciesId),
    Generated(GenPatParams),
}

/// Complete anatomical, visual, and behavioral specification of a fish species.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeciesSpec {
    pub id: String,
    pub generated: bool,
    pub kind: FishKind,
    pub biomes: Vec<usize>,
    pub len_range: [f64; 2],
    pub d: f64,
    pub hp: f64,
    pub nose: f64,
    pub back: f64,
    pub ped: f64,
    pub tail: TailSpec,
    pub dorsal: Option<FinSpec>,
    pub dorsal2: Option<[f64; 3]>,
    pub anal: Option<FinSpec>,
    pub pect: f64,
    pub eye: f64,
    pub eye_t: Option<f64>,
    pub scales: bool,
    pub shine: bool,
    pub lip: bool,
    pub col: FishColors,
    pub pat: SpeciesPat,
    pub glow: Option<GlowSpec>,
    pub night: f64,
    pub puff: bool,
    pub rare: bool,
    pub school: [i32; 2],
    pub speed: [f64; 2],
    pub z: [f64; 2],
    pub yr: [f64; 2],
}

/// 4-frame directional fish sprite set returned by [`make_fish`].
#[derive(Clone, Debug)]
pub struct FishSpriteSet {
    pub right: Vec<Spr>,
    pub left: Vec<Spr>,
    pub w: usize,
    pub h: usize,
    pub len: usize,
    pub ht: usize,
    pub lum: bool,
}

/// Inflated pufferfish left/right sprite pair returned by [`make_puffed`].
#[derive(Clone, Debug)]
pub struct PuffedSpritePair {
    pub right: Spr,
    pub left: Spr,
}

/// 6-frame pulsing jellyfish sprite set returned by [`make_jelly`].
#[derive(Clone, Debug)]
pub struct JellySpriteSet {
    pub frames: Vec<Spr>,
    pub w: usize,
    pub h: usize,
    pub hue: f64,
    pub bh: usize,
    pub kind: JellyKind,
    pub grad: Option<GradId>,
}

/// The 11 non-jellyfish special creature generators in `CREATURES`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CreatureKind {
    Turtle = 0,
    Manta = 1,
    Seahorse = 2,
    Crab = 3,
    Octopus = 4,
    Whale = 5,
    Snail = 6,
    Squid = 7,
    Cuttle = 8,
    Nautilus = 9,
    Mola = 10,
}

impl CreatureKind {
    pub const COUNT: usize = 11;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Turtle,
        Self::Manta,
        Self::Seahorse,
        Self::Crab,
        Self::Octopus,
        Self::Whale,
        Self::Snail,
        Self::Squid,
        Self::Cuttle,
        Self::Nautilus,
        Self::Mola,
    ];
}

/// Directional animated sprite set returned by [`make_creature`] and individual
/// creature generators.
#[derive(Clone, Debug)]
pub struct CreatureSpriteSet {
    pub right: Vec<Spr>,
    pub left: Vec<Spr>,
    pub w: usize,
    pub h: usize,
}

// ---------------------------------------------------------------------------
// 28 named species definitions & pattern evaluators (`SPECIES`)
// ---------------------------------------------------------------------------

#[inline]
fn band(t: f64, c: f64, w: f64) -> bool {
    (t - c).abs() < w
}

#[inline]
fn colors(back: &str, flank: &str, belly: &str, fin: &str, edge: &str) -> FishColors {
    FishColors {
        back: hex(back),
        flank: hex(flank),
        belly: hex(belly),
        fin: hex(fin),
        edge: hex(edge),
    }
}

/// Build the exact `SpeciesSpec` for one of the 28 named species in `SPECIES`.
pub fn species_spec(id: SpeciesId) -> SpeciesSpec {
    match id {
        SpeciesId::Clown => SpeciesSpec {
            id: "clown".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1],
            len_range: [14.0, 16.0],
            d: 0.5,
            hp: 0.55,
            nose: 0.42,
            back: 0.52,
            ped: 0.34,
            tail: TailSpec {
                kind: TailKind::Round,
                len_share: 0.2,
                height_ratio: 0.92,
            },
            dorsal: Some(FinSpec {
                t0: 0.2,
                t1: 0.78,
                height_ratio: 0.36,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.18,
                t1: 0.42,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            pect: 0.42,
            eye: 0.13,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#e8661a", "#f58a2a", "#f8a050", "#f07a22", "#2a1414"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [2, 3],
            speed: [7.0, 10.0],
            z: [0.95, 1.12],
            yr: [0.62, 0.86],
        },
        SpeciesId::Tang => SpeciesSpec {
            id: "tang".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 7],
            len_range: [22.0, 26.0],
            d: 0.62,
            hp: 0.55,
            nose: 0.3,
            back: 0.5,
            ped: 0.24,
            tail: TailSpec {
                kind: TailKind::Trunc,
                len_share: 0.18,
                height_ratio: 0.95,
            },
            dorsal: Some(FinSpec {
                t0: 0.12,
                t1: 0.85,
                height_ratio: 0.2,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.12,
                t1: 0.6,
                height_ratio: 0.18,
                style: FinStyle::Soft,
            }),
            pect: 0.36,
            eye: 0.11,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#1f4fd0", "#2a6ae8", "#3a86f0", "#1a2a7a", "#4a90ff"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 4],
            speed: [8.0, 12.0],
            z: [0.8, 1.15],
            yr: [0.3, 0.7],
        },
        SpeciesId::Emperor => SpeciesSpec {
            id: "emperor".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 5],
            len_range: [24.0, 28.0],
            d: 0.64,
            hp: 0.52,
            nose: 0.34,
            back: 0.5,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::Round,
                len_share: 0.17,
                height_ratio: 0.86,
            },
            dorsal: Some(FinSpec {
                t0: 0.08,
                t1: 0.7,
                height_ratio: 0.18,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.08,
                t1: 0.5,
                height_ratio: 0.18,
                style: FinStyle::Soft,
            }),
            pect: 0.36,
            eye: 0.11,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#203a9a", "#2a4cc0", "#3458c8", "#2a3a8a", "#ffd84a"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 2],
            speed: [5.0, 8.0],
            z: [0.85, 1.15],
            yr: [0.3, 0.65],
        },
        SpeciesId::Butterfly => SpeciesSpec {
            id: "butterfly".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 6],
            len_range: [16.0, 18.0],
            d: 0.72,
            hp: 0.5,
            nose: 0.2,
            back: 0.52,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::Round,
                len_share: 0.17,
                height_ratio: 0.78,
            },
            dorsal: Some(FinSpec {
                t0: 0.1,
                t1: 0.75,
                height_ratio: 0.2,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.1,
                t1: 0.5,
                height_ratio: 0.2,
                style: FinStyle::Soft,
            }),
            pect: 0.32,
            eye: 0.11,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#ffd23a", "#ffe04a", "#fff2b0", "#ffd23a", "#ffef9a"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [2, 2],
            speed: [6.0, 9.0],
            z: [0.85, 1.15],
            yr: [0.35, 0.75],
        },
        SpeciesId::Lion => SpeciesSpec {
            id: "lion".to_string(),
            generated: false,
            kind: FishKind::Lion,
            biomes: vec![5, 7, 1],
            len_range: [24.0, 28.0],
            d: 0.36,
            hp: 0.6,
            nose: 0.42,
            back: 0.5,
            ped: 0.32,
            tail: TailSpec {
                kind: TailKind::Round,
                len_share: 0.18,
                height_ratio: 0.95,
            },
            dorsal: Some(FinSpec {
                t0: 0.22,
                t1: 0.86,
                height_ratio: 0.85,
                style: FinStyle::Spiny,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.16,
                t1: 0.36,
                height_ratio: 0.4,
                style: FinStyle::Soft,
            }),
            pect: 0.0,
            eye: 0.13,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#c84a3a", "#e8dccc", "#f4ece0", "#e8c8b8", "#b03a30"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.5,
            puff: false,
            rare: false,
            school: [1, 1],
            speed: [3.0, 5.0],
            z: [0.9, 1.12],
            yr: [0.45, 0.8],
        },
        SpeciesId::Squirrel => SpeciesSpec {
            id: "squirrel".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 3, 7],
            len_range: [17.0, 19.0],
            d: 0.42,
            hp: 0.6,
            nose: 0.4,
            back: 0.5,
            ped: 0.24,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.22,
                height_ratio: 1.05,
            },
            dorsal: Some(FinSpec {
                t0: 0.2,
                t1: 0.82,
                height_ratio: 0.32,
                style: FinStyle::Spiny,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.18,
                t1: 0.4,
                height_ratio: 0.34,
                style: FinStyle::Soft,
            }),
            pect: 0.38,
            eye: 0.2,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#c4282a", "#e0443a", "#f08a7a", "#e8503a", "#ffd0c0"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 1.0,
            puff: false,
            rare: false,
            school: [3, 6],
            speed: [6.0, 9.0],
            z: [0.85, 1.12],
            yr: [0.4, 0.8],
        },
        SpeciesId::Cardinal => SpeciesSpec {
            id: "cardinal".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 0, 3],
            len_range: [11.0, 12.0],
            d: 0.4,
            hp: 0.6,
            nose: 0.42,
            back: 0.5,
            ped: 0.28,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.22,
                height_ratio: 0.95,
            },
            dorsal: Some(FinSpec {
                t0: 0.3,
                t1: 0.75,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.25,
                t1: 0.45,
                height_ratio: 0.26,
                style: FinStyle::Soft,
            }),
            pect: 0.32,
            eye: 0.18,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#c81e2a", "#e83a3a", "#f47a6a", "#e04040", "#ff9a8a"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [6, 12],
            speed: [8.0, 12.0],
            z: [0.8, 1.1],
            yr: [0.45, 0.8],
        },
        SpeciesId::Chromis => SpeciesSpec {
            id: "chromis".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 0, 7, 6],
            len_range: [11.0, 13.0],
            d: 0.44,
            hp: 0.58,
            nose: 0.36,
            back: 0.52,
            ped: 0.24,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.24,
                height_ratio: 1.05,
            },
            dorsal: Some(FinSpec {
                t0: 0.28,
                t1: 0.8,
                height_ratio: 0.26,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.24,
                t1: 0.46,
                height_ratio: 0.24,
                style: FinStyle::Soft,
            }),
            pect: 0.34,
            eye: 0.15,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#2a9ab8", "#46c8d8", "#a8ecf0", "#5ad0e0", "#c8f8ff"),
            pat: SpeciesPat::None,
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [8, 16],
            speed: [9.0, 14.0],
            z: [0.65, 1.1],
            yr: [0.2, 0.6],
        },
        SpeciesId::Sardine => SpeciesSpec {
            id: "sardine".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![2, 0, 5, 7],
            len_range: [12.0, 14.0],
            d: 0.22,
            hp: 0.6,
            nose: 0.32,
            back: 0.5,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.2,
                height_ratio: 1.05,
            },
            dorsal: Some(FinSpec {
                t0: 0.42,
                t1: 0.62,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.18,
                t1: 0.3,
                height_ratio: 0.2,
                style: FinStyle::Soft,
            }),
            pect: 0.4,
            eye: 0.2,
            eye_t: None,
            scales: false,
            shine: true,
            lip: false,
            col: colors("#2a5a86", "#b8cad8", "#f0f4f8", "#9fb2c4", "#d8e4ee"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [20, 36],
            speed: [12.0, 18.0],
            z: [0.6, 1.0],
            yr: [0.15, 0.55],
        },
        SpeciesId::Yellowtail => SpeciesSpec {
            id: "yellowtail".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![2, 7, 0],
            len_range: [32.0, 38.0],
            d: 0.27,
            hp: 0.58,
            nose: 0.3,
            back: 0.5,
            ped: 0.2,
            tail: TailSpec {
                kind: TailKind::Lunate,
                len_share: 0.18,
                height_ratio: 1.25,
            },
            dorsal: Some(FinSpec {
                t0: 0.2,
                t1: 0.62,
                height_ratio: 0.18,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.18,
                t1: 0.42,
                height_ratio: 0.14,
                style: FinStyle::Soft,
            }),
            pect: 0.36,
            eye: 0.13,
            eye_t: None,
            scales: false,
            shine: true,
            lip: false,
            col: colors("#3a5aa0", "#c8d4e0", "#f2f5f8", "#e8d030", "#fff090"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [3, 6],
            speed: [12.0, 17.0],
            z: [0.75, 1.05],
            yr: [0.2, 0.55],
        },
        SpeciesId::Barracuda => SpeciesSpec {
            id: "barracuda".to_string(),
            generated: false,
            kind: FishKind::Barra,
            biomes: vec![2, 7, 8],
            len_range: [42.0, 50.0],
            d: 0.14,
            hp: 0.5,
            nose: 0.3,
            back: 0.5,
            ped: 0.4,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.14,
                height_ratio: 1.9,
            },
            dorsal: Some(FinSpec {
                t0: 0.32,
                t1: 0.42,
                height_ratio: 0.7,
                style: FinStyle::Soft,
            }),
            dorsal2: Some([0.1, 0.18, 0.6]),
            anal: Some(FinSpec {
                t0: 0.15,
                t1: 0.24,
                height_ratio: 0.6,
                style: FinStyle::Soft,
            }),
            pect: 0.7,
            eye: 0.24,
            eye_t: None,
            scales: false,
            shine: true,
            lip: false,
            col: colors("#4a5f74", "#b8c4cc", "#eef2f4", "#7d8a96", "#c8d2da"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 3],
            speed: [10.0, 14.0],
            z: [0.8, 1.05],
            yr: [0.2, 0.5],
        },
        SpeciesId::Snapper => SpeciesSpec {
            id: "snapper".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![5, 7, 2],
            len_range: [24.0, 28.0],
            d: 0.4,
            hp: 0.55,
            nose: 0.3,
            back: 0.52,
            ped: 0.24,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.2,
                height_ratio: 0.95,
            },
            dorsal: Some(FinSpec {
                t0: 0.2,
                t1: 0.8,
                height_ratio: 0.26,
                style: FinStyle::Spiny,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.18,
                t1: 0.38,
                height_ratio: 0.28,
                style: FinStyle::Soft,
            }),
            pect: 0.4,
            eye: 0.12,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#1e2230", "#e8eaee", "#f6f6f8", "#2a2e3a", "#5a6070"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [2, 4],
            speed: [7.0, 10.0],
            z: [0.85, 1.12],
            yr: [0.35, 0.75],
        },
        SpeciesId::Trigger => SpeciesSpec {
            id: "trigger".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 0],
            len_range: [20.0, 24.0],
            d: 0.55,
            hp: 0.5,
            nose: 0.3,
            back: 0.5,
            ped: 0.28,
            tail: TailSpec {
                kind: TailKind::Trunc,
                len_share: 0.16,
                height_ratio: 0.82,
            },
            dorsal: Some(FinSpec {
                t0: 0.08,
                t1: 0.42,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            dorsal2: Some([0.62, 0.66, 0.4]),
            anal: Some(FinSpec {
                t0: 0.08,
                t1: 0.42,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            pect: 0.28,
            eye: 0.11,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#6a7a4a", "#d8c8a0", "#f0e8d0", "#c8b890", "#f0e0b8"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 1],
            speed: [5.0, 8.0],
            z: [0.9, 1.12],
            yr: [0.45, 0.8],
        },
        SpeciesId::Parrot => SpeciesSpec {
            id: "parrot".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 5],
            len_range: [30.0, 34.0],
            d: 0.38,
            hp: 0.55,
            nose: 0.42,
            back: 0.5,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::Lunate,
                len_share: 0.17,
                height_ratio: 1.0,
            },
            dorsal: Some(FinSpec {
                t0: 0.15,
                t1: 0.82,
                height_ratio: 0.16,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.15,
                t1: 0.45,
                height_ratio: 0.16,
                style: FinStyle::Soft,
            }),
            pect: 0.36,
            eye: 0.11,
            eye_t: None,
            scales: true,
            shine: false,
            lip: false,
            col: colors("#1a8a7a", "#2ab89a", "#7ad8b8", "#e85a9a", "#ffb0d0"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 2],
            speed: [6.0, 9.0],
            z: [0.85, 1.12],
            yr: [0.45, 0.8],
        },
        SpeciesId::Koi => SpeciesSpec {
            id: "koi".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![6],
            len_range: [28.0, 32.0],
            d: 0.3,
            hp: 0.6,
            nose: 0.42,
            back: 0.48,
            ped: 0.32,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.2,
                height_ratio: 1.1,
            },
            dorsal: Some(FinSpec {
                t0: 0.3,
                t1: 0.7,
                height_ratio: 0.18,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.2,
                t1: 0.32,
                height_ratio: 0.18,
                style: FinStyle::Soft,
            }),
            pect: 0.46,
            eye: 0.1,
            eye_t: None,
            scales: true,
            shine: false,
            lip: false,
            col: colors("#f4f0ea", "#ffffff", "#fff8f2", "#ffe8e0", "#ffffff"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 2],
            speed: [5.0, 7.0],
            z: [0.9, 1.12],
            yr: [0.35, 0.7],
        },
        SpeciesId::Goldfish => SpeciesSpec {
            id: "goldfish".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![6, 0],
            len_range: [16.0, 18.0],
            d: 0.5,
            hp: 0.6,
            nose: 0.42,
            back: 0.52,
            ped: 0.32,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.26,
                height_ratio: 1.15,
            },
            dorsal: Some(FinSpec {
                t0: 0.3,
                t1: 0.72,
                height_ratio: 0.34,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.2,
                t1: 0.36,
                height_ratio: 0.24,
                style: FinStyle::Soft,
            }),
            pect: 0.36,
            eye: 0.13,
            eye_t: None,
            scales: true,
            shine: false,
            lip: false,
            col: colors("#e8621a", "#ff8a2a", "#ffc47a", "#ff9a4a", "#ffe0b0"),
            pat: SpeciesPat::None,
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 3],
            speed: [6.0, 9.0],
            z: [0.85, 1.12],
            yr: [0.3, 0.7],
        },
        SpeciesId::Tetra => SpeciesSpec {
            id: "tetra".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![6, 0, 1],
            len_range: [10.0, 11.0],
            d: 0.28,
            hp: 0.6,
            nose: 0.42,
            back: 0.5,
            ped: 0.32,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.22,
                height_ratio: 1.0,
            },
            dorsal: Some(FinSpec {
                t0: 0.42,
                t1: 0.58,
                height_ratio: 0.32,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.2,
                t1: 0.36,
                height_ratio: 0.24,
                style: FinStyle::Soft,
            }),
            pect: 0.3,
            eye: 0.2,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#3a4a6a", "#c8d8e8", "#e8eef4", "#b8c8d8", "#e0e8f0"),
            pat: SpeciesPat::Named(id),
            glow: Some(GlowSpec {
                color: hex("#38f0ff"),
                r: 7.0,
                i: 0.2,
            }),
            night: 0.0,
            puff: false,
            rare: false,
            school: [10, 22],
            speed: [10.0, 16.0],
            z: [0.75, 1.1],
            yr: [0.25, 0.7],
        },
        SpeciesId::Grouper => SpeciesSpec {
            id: "grouper".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![5, 7, 2, 3],
            len_range: [38.0, 46.0],
            d: 0.36,
            hp: 0.55,
            nose: 0.4,
            back: 0.5,
            ped: 0.32,
            tail: TailSpec {
                kind: TailKind::Round,
                len_share: 0.16,
                height_ratio: 0.82,
            },
            dorsal: Some(FinSpec {
                t0: 0.16,
                t1: 0.85,
                height_ratio: 0.18,
                style: FinStyle::Spiny,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.14,
                t1: 0.38,
                height_ratio: 0.2,
                style: FinStyle::Soft,
            }),
            pect: 0.36,
            eye: 0.08,
            eye_t: None,
            scales: true,
            shine: false,
            lip: true,
            col: colors("#5a4030", "#8a6448", "#c8a47a", "#6a4a38", "#a8805a"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 1],
            speed: [3.0, 5.0],
            z: [0.9, 1.12],
            yr: [0.5, 0.85],
        },
        SpeciesId::Lantern => SpeciesSpec {
            id: "lantern".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![8, 3, 4],
            len_range: [11.0, 13.0],
            d: 0.25,
            hp: 0.65,
            nose: 0.5,
            back: 0.5,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.2,
                height_ratio: 1.0,
            },
            dorsal: Some(FinSpec {
                t0: 0.4,
                t1: 0.6,
                height_ratio: 0.26,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.2,
                t1: 0.4,
                height_ratio: 0.2,
                style: FinStyle::Soft,
            }),
            pect: 0.3,
            eye: 0.26,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#1e2238", "#3a3f5a", "#5a6078", "#2a2e44", "#4a5070"),
            pat: SpeciesPat::Named(id),
            glow: Some(GlowSpec {
                color: hex("#7affff"),
                r: 8.0,
                i: 0.45,
            }),
            night: 1.0,
            puff: false,
            rare: false,
            school: [6, 12],
            speed: [8.0, 12.0],
            z: [0.65, 1.1],
            yr: [0.2, 0.8],
        },
        SpeciesId::Glowfin => SpeciesSpec {
            id: "glowfin".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![3, 8],
            len_range: [10.0, 11.0],
            d: 0.3,
            hp: 0.6,
            nose: 0.42,
            back: 0.5,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.24,
                height_ratio: 1.05,
            },
            dorsal: Some(FinSpec {
                t0: 0.4,
                t1: 0.62,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.2,
                t1: 0.36,
                height_ratio: 0.22,
                style: FinStyle::Soft,
            }),
            pect: 0.3,
            eye: 0.18,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#1e4a40", "#3a7a68", "#8ad8b8", "#5affb0", "#a8ffd8"),
            pat: SpeciesPat::Named(id),
            glow: Some(GlowSpec {
                color: hex("#7dffb8"),
                r: 8.0,
                i: 0.45,
            }),
            night: 1.0,
            puff: false,
            rare: false,
            school: [8, 16],
            speed: [10.0, 14.0],
            z: [0.7, 1.1],
            yr: [0.3, 0.8],
        },
        SpeciesId::Puffer => SpeciesSpec {
            id: "puffer".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 0, 7],
            len_range: [17.0, 19.0],
            d: 0.5,
            hp: 0.55,
            nose: 0.5,
            back: 0.5,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::Round,
                len_share: 0.17,
                height_ratio: 0.7,
            },
            dorsal: Some(FinSpec {
                t0: 0.18,
                t1: 0.3,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.16,
                t1: 0.28,
                height_ratio: 0.28,
                style: FinStyle::Soft,
            }),
            pect: 0.34,
            eye: 0.15,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#8a7a3a", "#c8b468", "#f8f2da", "#d8c070", "#f8e8a0"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: true,
            rare: false,
            school: [1, 1],
            speed: [3.0, 5.0],
            z: [0.9, 1.12],
            yr: [0.35, 0.75],
        },
        SpeciesId::Moray => SpeciesSpec {
            id: "moray".to_string(),
            generated: false,
            kind: FishKind::Eel,
            biomes: vec![5, 7, 3, 1],
            len_range: [52.0, 62.0],
            d: 0.085,
            hp: 0.82,
            nose: 0.62,
            back: 0.5,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::None,
                len_share: 0.0,
                height_ratio: 0.0,
            },
            dorsal: Some(FinSpec {
                t0: 0.02,
                t1: 0.86,
                height_ratio: 0.32,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.02,
                t1: 0.5,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            pect: 0.0,
            eye: 0.2,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#3a4a2a", "#5a6a3a", "#8a945a", "#4a5a32", "#6a7a42"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 1],
            speed: [3.0, 4.0],
            z: [0.95, 1.1],
            yr: [0.7, 0.9],
        },
        SpeciesId::Tuna => SpeciesSpec {
            id: "tuna".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![2, 0, 7],
            len_range: [50.0, 60.0],
            d: 0.27,
            hp: 0.52,
            nose: 0.3,
            back: 0.5,
            ped: 0.12,
            tail: TailSpec {
                kind: TailKind::Lunate,
                len_share: 0.2,
                height_ratio: 1.2,
            },
            dorsal: Some(FinSpec {
                t0: 0.5,
                t1: 0.64,
                height_ratio: 0.38,
                style: FinStyle::Tri,
            }),
            dorsal2: Some([0.18, 0.24, 0.28]),
            anal: Some(FinSpec {
                t0: 0.18,
                t1: 0.24,
                height_ratio: 0.26,
                style: FinStyle::Tri,
            }),
            pect: 0.5,
            eye: 0.08,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#1c2c5a", "#7e94b0", "#e8eef2", "#24345e", "#33456e"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: true,
            school: [3, 6],
            speed: [16.0, 22.0],
            z: [0.8, 1.0],
            yr: [0.2, 0.55],
        },
        SpeciesId::Humphead => SpeciesSpec {
            id: "humphead".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 5],
            len_range: [56.0, 66.0],
            d: 0.42,
            hp: 0.55,
            nose: 0.44,
            back: 0.5,
            ped: 0.3,
            tail: TailSpec {
                kind: TailKind::Round,
                len_share: 0.17,
                height_ratio: 0.82,
            },
            dorsal: Some(FinSpec {
                t0: 0.15,
                t1: 0.85,
                height_ratio: 0.15,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.12,
                t1: 0.42,
                height_ratio: 0.2,
                style: FinStyle::Soft,
            }),
            pect: 0.38,
            eye: 0.07,
            eye_t: None,
            scales: true,
            shine: false,
            lip: true,
            col: colors("#2a6066", "#3a8684", "#86bcaa", "#2c5a78", "#5aa0a0"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: true,
            school: [1, 1],
            speed: [3.0, 5.0],
            z: [0.9, 1.08],
            yr: [0.45, 0.8],
        },
        SpeciesId::Anthias => SpeciesSpec {
            id: "anthias".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 5, 0],
            len_range: [11.0, 13.0],
            d: 0.38,
            hp: 0.58,
            nose: 0.4,
            back: 0.5,
            ped: 0.26,
            tail: TailSpec {
                kind: TailKind::Lunate,
                len_share: 0.24,
                height_ratio: 1.25,
            },
            dorsal: Some(FinSpec {
                t0: 0.2,
                t1: 0.82,
                height_ratio: 0.3,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.2,
                t1: 0.4,
                height_ratio: 0.26,
                style: FinStyle::Soft,
            }),
            pect: 0.34,
            eye: 0.16,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#ff6e48", "#ff9468", "#ffc8a0", "#ffb03a", "#ffd06a"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [8, 16],
            speed: [8.0, 12.0],
            z: [0.75, 1.1],
            yr: [0.25, 0.7],
        },
        SpeciesId::Cowfish => SpeciesSpec {
            id: "cowfish".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![1, 0, 9],
            len_range: [14.0, 16.0],
            d: 0.5,
            hp: 0.52,
            nose: 0.5,
            back: 0.5,
            ped: 0.34,
            tail: TailSpec {
                kind: TailKind::Round,
                len_share: 0.2,
                height_ratio: 0.75,
            },
            dorsal: Some(FinSpec {
                t0: 0.22,
                t1: 0.32,
                height_ratio: 0.26,
                style: FinStyle::Soft,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.18,
                t1: 0.28,
                height_ratio: 0.24,
                style: FinStyle::Soft,
            }),
            pect: 0.3,
            eye: 0.14,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#e0b818", "#ffd83a", "#fff0a0", "#f0c83a", "#ffe070"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [1, 2],
            speed: [3.0, 5.0],
            z: [0.9, 1.12],
            yr: [0.45, 0.8],
        },
        SpeciesId::Bream => SpeciesSpec {
            id: "bream".to_string(),
            generated: false,
            kind: FishKind::Normal,
            biomes: vec![0, 6, 5, 9],
            len_range: [22.0, 26.0],
            d: 0.42,
            hp: 0.55,
            nose: 0.32,
            back: 0.5,
            ped: 0.24,
            tail: TailSpec {
                kind: TailKind::Fork,
                len_share: 0.2,
                height_ratio: 1.1,
            },
            dorsal: Some(FinSpec {
                t0: 0.2,
                t1: 0.8,
                height_ratio: 0.22,
                style: FinStyle::Spiny,
            }),
            dorsal2: None,
            anal: Some(FinSpec {
                t0: 0.18,
                t1: 0.4,
                height_ratio: 0.2,
                style: FinStyle::Soft,
            }),
            pect: 0.38,
            eye: 0.12,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#6a7a88", "#b8c4cc", "#eef2f4", "#8a9aa8", "#c8d0d8"),
            pat: SpeciesPat::Named(id),
            glow: None,
            night: 0.0,
            puff: false,
            rare: false,
            school: [4, 8],
            speed: [8.0, 11.0],
            z: [0.8, 1.1],
            yr: [0.4, 0.8],
        },
        SpeciesId::Shark => SpeciesSpec {
            id: "shark".to_string(),
            generated: false,
            kind: FishKind::Shark,
            biomes: vec![1, 2, 7],
            len_range: [64.0, 76.0],
            d: 0.2,
            hp: 0.55,
            nose: 0.2,
            back: 0.5,
            ped: 0.24,
            tail: TailSpec {
                kind: TailKind::Shark,
                len_share: 0.22,
                height_ratio: 1.7,
            },
            dorsal: Some(FinSpec {
                t0: 0.48,
                t1: 0.62,
                height_ratio: 0.95,
                style: FinStyle::Tri,
            }),
            dorsal2: Some([0.14, 0.2, 0.3]),
            anal: Some(FinSpec {
                t0: 0.12,
                t1: 0.18,
                height_ratio: 0.35,
                style: FinStyle::Tri,
            }),
            pect: 1.1,
            eye: 0.08,
            eye_t: None,
            scales: false,
            shine: false,
            lip: false,
            col: colors("#56646e", "#7a8890", "#e8ecee", "#5a6870", "#2a3036"),
            pat: SpeciesPat::None,
            glow: None,
            night: 0.0,
            puff: false,
            rare: true,
            school: [1, 1],
            speed: [8.0, 11.0],
            z: [0.85, 1.0],
            yr: [0.25, 0.55],
        },
    }
}

/// Return all 28 named `SpeciesSpec` entries in exact `SPECIES` table order.
pub fn all_named_species() -> Vec<SpeciesSpec> {
    SpeciesId::ALL.into_iter().map(species_spec).collect()
}

fn eval_named_pat(
    id: SpeciesId,
    r: FishRegion,
    t: f64,
    v: f64,
    x: usize,
    y: usize,
    seed: u32,
) -> Option<PatHit> {
    match id {
        SpeciesId::Clown => {
            const BANDS: [(f64, f64); 3] = [(0.8, 0.055), (0.48, 0.07), (0.04, 0.05)];
            if r == FishRegion::Body {
                for (c, w) in BANDS {
                    if band(t, c, w) {
                        return Some(PatHit::solid(hex("#fff8f0")));
                    }
                    if band(t, c, w + 0.045) {
                        return Some(PatHit::solid(hex("#1e1418")));
                    }
                }
            }
            if r != FishRegion::Body && r != FishRegion::Pect && v > 0.78 {
                return Some(PatHit::solid(hex("#1e1418")));
            }
            None
        }
        SpeciesId::Tang => {
            if r == FishRegion::Tail {
                return if v > 0.25 && v < 0.75 {
                    Some(PatHit::solid(hex("#ffd23a")))
                } else {
                    None
                };
            }
            if r == FishRegion::Body {
                let yy = 0.32 + 0.12 * (t * 7.0).sin();
                let mid_bump =
                    if t > 0.3 && t < 0.55 { 1.0 } else { 0.0 } * if v > 0.3 { 1.0 } else { 0.0 };
                if t > 0.12
                    && t < 0.82
                    && v > yy - 0.14
                    && v < yy + 0.06 + 0.25 * mid_bump
                    && v < 0.68
                {
                    return Some(PatHit::solid(hex("#121a46")));
                }
                if t < 0.14 && v > 0.3 && v < 0.7 {
                    return Some(PatHit::solid(hex("#ffd23a")));
                }
            }
            if r == FishRegion::Dorsal || r == FishRegion::Anal {
                return Some(PatHit::solid(hex("#121a46")));
            }
            None
        }
        SpeciesId::Emperor => {
            if r == FishRegion::Tail {
                return Some(PatHit::solid(hex("#ffcf2a")));
            }
            if r == FishRegion::Body {
                if t > 0.78 && t < 0.9 && v > 0.12 && v < 0.62 {
                    return Some(PatHit::solid(hex("#141830")));
                }
                if t > 0.72 && t < 0.78 && v > 0.1 {
                    return Some(PatHit::solid(hex("#80c8ff")));
                }
                if t < 0.72 && ((v * 9.0 + t * 2.2 + 0.2 * (t * 9.0).sin()) % 1.0) < 0.42 {
                    return Some(PatHit::solid(hex("#ffd23a")));
                }
            }
            if r == FishRegion::Dorsal || r == FishRegion::Anal {
                return Some(PatHit::solid(if (((t * 14.0) as i32) % 2) != 0 {
                    hex("#ffd23a")
                } else {
                    hex("#2a3a8a")
                }));
            }
            None
        }
        SpeciesId::Butterfly => {
            if r == FishRegion::Body {
                if t > 0.8 && t < 0.88 && v > 0.08 && v < 0.9 {
                    return Some(PatHit::solid(hex("#1c1a2a")));
                }
                if t > 0.88 && t < 0.92 {
                    return Some(PatHit::solid(hex("#fffbe8")));
                }
                if t > 0.25 && t < 0.42 && v > 0.15 && v < 0.4 {
                    return Some(PatHit::solid(
                        if t > 0.3 && t < 0.38 && v > 0.2 && v < 0.35 {
                            hex("#1c1a2a")
                        } else {
                            hex("#fff4d8")
                        },
                    ));
                }
            }
            if r == FishRegion::Dorsal && t < 0.35 {
                return Some(PatHit::solid(hex("#1c1a2a")));
            }
            None
        }
        SpeciesId::Lion => {
            if r == FishRegion::Body {
                let k = (t * 11.0 + v * 1.4) % 1.0;
                if k < 0.42 {
                    return Some(PatHit::solid(if v < 0.45 {
                        hex("#8a2a24")
                    } else {
                        hex("#b8483a")
                    }));
                }
            }
            if r == FishRegion::Tail || r == FishRegion::Anal {
                return if ((((t + v) * 8.0) as i32) % 2) != 0 {
                    Some(PatHit::solid(hex("#b03a30")))
                } else {
                    None
                };
            }
            if r == FishRegion::Dorsal {
                return Some(PatHit::solid(if (((v * 5.0) as i32) % 2) != 0 {
                    hex("#b03a30")
                } else {
                    hex("#f0e4d8")
                }));
            }
            None
        }
        SpeciesId::Squirrel => {
            if r == FishRegion::Body && t < 0.8 && ((v * 6.0) % 1.0) < 0.28 && v > 0.2 && v < 0.85 {
                Some(PatHit::solid(hex("#ffc8b8")))
            } else {
                None
            }
        }
        SpeciesId::Cardinal => {
            if r == FishRegion::Body && t > 0.7 && t < 0.92 && v > 0.42 && v < 0.55 {
                Some(PatHit::solid(hex("#2a1018")))
            } else {
                None
            }
        }
        SpeciesId::Sardine => {
            if r == FishRegion::Body && v > 0.28 && v < 0.38 && t > 0.15 && t < 0.85 {
                Some(PatHit::solid(hex("#78a8d0")))
            } else {
                None
            }
        }
        SpeciesId::Yellowtail => {
            if r == FishRegion::Body
                && v > 0.44
                && v < 0.56 + 0.04 * (t * 8.0).sin()
                && t > 0.05
                && t < 0.9
            {
                return Some(PatHit::solid(hex("#f0d43a")));
            }
            if r == FishRegion::Tail {
                return Some(PatHit::solid(hex("#f0d02a")));
            }
            None
        }
        SpeciesId::Barracuda => {
            if r == FishRegion::Body && v < 0.5 && t > 0.15 && t < 0.78 && ((t * 16.0) % 1.0) < 0.35
            {
                Some(PatHit::solid(hex("#3a4858")))
            } else {
                None
            }
        }
        SpeciesId::Snapper => {
            if r == FishRegion::Body {
                if v < 0.4 && ((t * 5.0 + v) % 1.0) < 0.55 {
                    return Some(PatHit::solid(hex("#1e2230")));
                }
                if t > 0.85 && v < 0.5 {
                    return Some(PatHit::solid(hex("#1e2230")));
                }
            }
            if r == FishRegion::Tail && v > 0.4 && v < 0.6 {
                return Some(PatHit::solid(hex("#e8eaee")));
            }
            None
        }
        SpeciesId::Trigger => {
            if r != FishRegion::Body {
                return None;
            }
            if t > 0.74 && v > 0.42 && v < 0.6 && (((t * 40.0) as i32) % 3) == 0 {
                return Some(PatHit::solid(hex("#3a8ae0")));
            }
            if t > 0.3 && t < 0.66 && v < 0.34 {
                return Some(PatHit::solid(hex("#5a5a3a")));
            }
            if t > 0.18 && t < 0.3 && v > 0.55 {
                return Some(PatHit::solid(hex("#e8a040")));
            }
            None
        }
        SpeciesId::Parrot => {
            if r == FishRegion::Body {
                if t > 0.92 && v > 0.45 && v < 0.75 {
                    return Some(PatHit::solid(hex("#e8f0d0")));
                }
                if t > 0.7 && t < 0.92 && v > 0.55 {
                    return Some(PatHit::solid(hex("#ffb03a")));
                }
            }
            if r == FishRegion::Tail {
                return Some(PatHit::solid(if v < 0.2 || v > 0.8 {
                    hex("#e85a9a")
                } else {
                    hex("#2ab89a")
                }));
            }
            None
        }
        SpeciesId::Koi => {
            if r == FishRegion::Body && v < 0.72 && vn2(t * 7.0, v * 3.0, seed) > 0.55 {
                Some(PatHit::solid(hex("#f05a2a")))
            } else if r == FishRegion::Body && v < 0.5 && vn2(t * 9.0 + 40.0, v * 4.0, seed) > 0.74
            {
                Some(PatHit::solid(hex("#1a1418")))
            } else {
                None
            }
        }
        SpeciesId::Tetra => {
            if r != FishRegion::Body {
                return None;
            }
            if v > 0.28 && v < 0.46 && t > 0.3 {
                return Some(PatHit::glow(hex("#38f0ff")));
            }
            if v > 0.5 && t < 0.5 {
                return Some(PatHit::solid(hex("#ff3b4e")));
            }
            None
        }
        SpeciesId::Grouper => {
            if r == FishRegion::Body && v < 0.8 && vn2(x as f64 * 0.3, y as f64 * 0.4, seed) > 0.6 {
                Some(PatHit::solid(hex("#6a4a34")))
            } else {
                None
            }
        }
        SpeciesId::Lantern => {
            if r == FishRegion::Body
                && v > 0.72
                && v < 0.9
                && x.is_multiple_of(2)
                && t > 0.12
                && t < 0.88
            {
                Some(PatHit::glow(hex("#7affff")))
            } else {
                None
            }
        }
        SpeciesId::Glowfin => {
            if r == FishRegion::Tail {
                Some(PatHit::glow(hex("#7dffb8")))
            } else {
                None
            }
        }
        SpeciesId::Puffer => {
            if r == FishRegion::Body
                && v < 0.6
                && hash2(x as i32, y as i32, seed) < 0.16
                && ((x + y) & 1) == 0
            {
                Some(PatHit::solid(hex("#4a3a1a")))
            } else {
                None
            }
        }
        SpeciesId::Moray => {
            if vn2(x as f64 * 0.35, y as f64 * 0.5, seed) > 0.58 {
                Some(PatHit::solid(hex("#c8c060")))
            } else {
                None
            }
        }
        SpeciesId::Tuna => {
            if r == FishRegion::Body {
                if t < 0.2 && (v < 0.13 || v > 0.87) && (x & 1) != 0 {
                    return Some(PatHit::solid(hex("#ffd23a")));
                }
                if t > 0.25 && t < 0.85 && v > 0.33 && v < 0.38 {
                    return Some(PatHit::solid(hex("#c8c070")));
                }
            }
            None
        }
        SpeciesId::Humphead => {
            if r == FishRegion::Body
                && t > 0.7
                && (x as f64 * 1.3 + (y as f64 * 0.9).sin() * 2.4).sin() > 0.82
            {
                return Some(PatHit::solid(hex("#d6eaa0")));
            }
            if matches!(r, FishRegion::Dorsal | FishRegion::Anal | FishRegion::Tail)
                && (x + y).is_multiple_of(4)
            {
                return Some(PatHit::solid(hex("#7fc8c0")));
            }
            None
        }
        SpeciesId::Anthias => {
            if r == FishRegion::Body && t > 0.62 && v > 0.46 && v < 0.56 {
                Some(PatHit::solid(hex("#c890ff")))
            } else {
                None
            }
        }
        SpeciesId::Cowfish => {
            if r == FishRegion::Body
                && hash2((x >> 1) as i32, (y >> 1) as i32, seed) < 0.22
                && ((x + y) & 1) == 0
            {
                Some(PatHit::solid(hex("#25284a")))
            } else {
                None
            }
        }
        SpeciesId::Bream => {
            if r == FishRegion::Body && v > 0.3 && v < 0.78 && y.is_multiple_of(3) {
                Some(PatHit::solid(hex("#d4bf72")))
            } else {
                None
            }
        }
        SpeciesId::Chromis | SpeciesId::Goldfish | SpeciesId::Shark => None,
    }
}

// ---------------------------------------------------------------------------
// Procedural species generator (`GEN_BODY` x `GEN_PATS` x `GEN_HUES`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct GenBodySpec {
    len: [f64; 2],
    d: [f64; 2],
    nose: [f64; 2],
    hp: [f64; 2],
    ped: [f64; 2],
    tail: &'static [TailSpec],
    dorsal: [f64; 3],
    anal: [f64; 3],
    pect: f64,
    eye: f64,
    spiny: bool,
}

const TAIL_DISC: [TailSpec; 2] = [
    TailSpec {
        kind: TailKind::Round,
        len_share: 0.17,
        height_ratio: 0.8,
    },
    TailSpec {
        kind: TailKind::Trunc,
        len_share: 0.16,
        height_ratio: 0.85,
    },
];
const TAIL_OVAL: [TailSpec; 1] = [TailSpec {
    kind: TailKind::Fork,
    len_share: 0.24,
    height_ratio: 1.05,
}];
const TAIL_SLIM: [TailSpec; 1] = [TailSpec {
    kind: TailKind::Fork,
    len_share: 0.22,
    height_ratio: 1.0,
}];
const TAIL_TORPEDO: [TailSpec; 2] = [
    TailSpec {
        kind: TailKind::Fork,
        len_share: 0.2,
        height_ratio: 0.95,
    },
    TailSpec {
        kind: TailKind::Lunate,
        len_share: 0.18,
        height_ratio: 1.1,
    },
];
const TAIL_ROUND: [TailSpec; 2] = [
    TailSpec {
        kind: TailKind::Fork,
        len_share: 0.26,
        height_ratio: 1.15,
    },
    TailSpec {
        kind: TailKind::Round,
        len_share: 0.2,
        height_ratio: 0.9,
    },
];
const TAIL_WEDGE: [TailSpec; 2] = [
    TailSpec {
        kind: TailKind::Trunc,
        len_share: 0.18,
        height_ratio: 0.95,
    },
    TailSpec {
        kind: TailKind::Lunate,
        len_share: 0.17,
        height_ratio: 1.05,
    },
];
const TAIL_SAIL: [TailSpec; 1] = [TailSpec {
    kind: TailKind::Lunate,
    len_share: 0.17,
    height_ratio: 1.0,
}];
const TAIL_WRASSE: [TailSpec; 2] = [
    TailSpec {
        kind: TailKind::Round,
        len_share: 0.15,
        height_ratio: 0.85,
    },
    TailSpec {
        kind: TailKind::Trunc,
        len_share: 0.15,
        height_ratio: 0.9,
    },
];
const TAIL_BOX: [TailSpec; 1] = [TailSpec {
    kind: TailKind::Round,
    len_share: 0.2,
    height_ratio: 0.75,
}];

const GEN_BODY: [GenBodySpec; 9] = [
    GenBodySpec {
        len: [14.0, 20.0],
        d: [0.62, 0.78],
        nose: [0.2, 0.32],
        hp: [0.48, 0.55],
        ped: [0.24, 0.3],
        tail: &TAIL_DISC,
        dorsal: [0.1, 0.78, 0.22],
        anal: [0.1, 0.52, 0.2],
        pect: 0.32,
        eye: 0.11,
        spiny: false,
    },
    GenBodySpec {
        len: [10.0, 14.0],
        d: [0.42, 0.52],
        nose: [0.34, 0.42],
        hp: [0.55, 0.6],
        ped: [0.24, 0.3],
        tail: &TAIL_OVAL,
        dorsal: [0.28, 0.8, 0.26],
        anal: [0.24, 0.46, 0.24],
        pect: 0.34,
        eye: 0.16,
        spiny: false,
    },
    GenBodySpec {
        len: [9.0, 13.0],
        d: [0.22, 0.3],
        nose: [0.36, 0.44],
        hp: [0.58, 0.64],
        ped: [0.3, 0.34],
        tail: &TAIL_SLIM,
        dorsal: [0.42, 0.6, 0.3],
        anal: [0.2, 0.36, 0.24],
        pect: 0.3,
        eye: 0.19,
        spiny: false,
    },
    GenBodySpec {
        len: [18.0, 28.0],
        d: [0.32, 0.4],
        nose: [0.28, 0.36],
        hp: [0.52, 0.58],
        ped: [0.22, 0.28],
        tail: &TAIL_TORPEDO,
        dorsal: [0.2, 0.8, 0.26],
        anal: [0.18, 0.38, 0.26],
        pect: 0.4,
        eye: 0.12,
        spiny: true,
    },
    GenBodySpec {
        len: [12.0, 18.0],
        d: [0.5, 0.58],
        nose: [0.4, 0.48],
        hp: [0.55, 0.6],
        ped: [0.3, 0.34],
        tail: &TAIL_ROUND,
        dorsal: [0.3, 0.72, 0.32],
        anal: [0.2, 0.36, 0.24],
        pect: 0.36,
        eye: 0.14,
        spiny: false,
    },
    GenBodySpec {
        len: [16.0, 24.0],
        d: [0.55, 0.64],
        nose: [0.28, 0.34],
        hp: [0.52, 0.56],
        ped: [0.22, 0.26],
        tail: &TAIL_WEDGE,
        dorsal: [0.12, 0.85, 0.2],
        anal: [0.12, 0.6, 0.18],
        pect: 0.36,
        eye: 0.11,
        spiny: false,
    },
    GenBodySpec {
        len: [14.0, 20.0],
        d: [0.58, 0.66],
        nose: [0.18, 0.26],
        hp: [0.5, 0.55],
        ped: [0.22, 0.26],
        tail: &TAIL_SAIL,
        dorsal: [0.4, 0.75, 0.62],
        anal: [0.3, 0.55, 0.44],
        pect: 0.3,
        eye: 0.11,
        spiny: false,
    },
    GenBodySpec {
        len: [14.0, 22.0],
        d: [0.26, 0.32],
        nose: [0.4, 0.48],
        hp: [0.55, 0.6],
        ped: [0.3, 0.34],
        tail: &TAIL_WRASSE,
        dorsal: [0.15, 0.85, 0.16],
        anal: [0.15, 0.45, 0.16],
        pect: 0.36,
        eye: 0.12,
        spiny: false,
    },
    GenBodySpec {
        len: [12.0, 16.0],
        d: [0.5, 0.56],
        nose: [0.46, 0.54],
        hp: [0.5, 0.56],
        ped: [0.32, 0.36],
        tail: &TAIL_BOX,
        dorsal: [0.2, 0.32, 0.28],
        anal: [0.16, 0.28, 0.26],
        pect: 0.32,
        eye: 0.14,
        spiny: false,
    },
];

const GEN_HUES: [(f64, f64); 18] = [
    (2.0, 0.82),
    (14.0, 0.88),
    (28.0, 0.9),
    (44.0, 0.92),
    (54.0, 0.88),
    (80.0, 0.6),
    (120.0, 0.55),
    (165.0, 0.6),
    (185.0, 0.72),
    (200.0, 0.78),
    (218.0, 0.75),
    (240.0, 0.6),
    (262.0, 0.6),
    (285.0, 0.62),
    (310.0, 0.7),
    (335.0, 0.75),
    (210.0, 0.12),
    (30.0, 0.25),
];

const GEN_PATS: [GenPatKind; 13] = [
    GenPatKind::Plain,
    GenPatKind::Bands,
    GenPatKind::Stripe,
    GenPatKind::Spots,
    GenPatKind::Saddle,
    GenPatKind::Split,
    GenPatKind::Tailspot,
    GenPatKind::Mask,
    GenPatKind::Dots,
    GenPatKind::Zebra,
    GenPatKind::Blotch,
    GenPatKind::Faded,
    GenPatKind::Twin,
];

/// Generate a procedural reef/abyss fish species (`genSpecies` in `e3_fish.js`).
pub fn gen_species(seed: u32, biome_idx: usize) -> SpeciesSpec {
    let mut r = Rng::new(seed);
    let b = *r.pick(&GEN_BODY);
    let (h1, s1) = *r.pick(&GEN_HUES);
    let h2_off = *r.pick(&[0.0, 30.0, 150.0, 180.0, 200.0, 330.0, 90.0]);
    let h2 = (h1 + h2_off) % 360.0;
    let s2 = r.r(0.45, 0.9);
    let dark = r.next() < 0.28;
    let l1 = if dark {
        r.r(0.22, 0.32)
    } else {
        r.r(0.48, 0.62)
    };
    let pc = if r.next() < 0.3 {
        if dark { hex("#f4f0e6") } else { hex("#1e1a26") }
    } else {
        let l2 = if dark { r.r(0.6, 0.75) } else { r.r(0.3, 0.72) };
        hsl(h2, s2, l2)
    };
    let base = hsl(h1, s1, l1);
    let flank = hsl(h1, s1 * 0.95, l1 + 0.08);
    let belly = hsl(h1, s1 * 0.6, (l1 + 0.24).min(0.9));
    let finc = if r.next() < 0.4 {
        pc
    } else {
        let f_off = *r.pick(&[0.0, 20.0, -20.0, 180.0]);
        hsl((h1 + f_off) % 360.0, s1, l1 + 0.04)
    };
    let pat = *r.pick(&GEN_PATS);
    let n_bands = r.ri(1, 4);
    let band_w = r.r(0.04, 0.08);
    let stripe_v = r.r(0.3, 0.6);
    let pseed = r.ri(1, 1_000_000) as u32;
    let edge = if r.next() < 0.35 {
        if dark {
            hex("#ffd23a")
        } else {
            hsl(h2, 0.8, 0.75)
        }
    } else {
        hsl(h1, s1, l1 + 0.18)
    };
    let tail_c = if r.next() < 0.3 { Some(pc) } else { None };
    let glow = (biome_idx == 3 || biome_idx == 8) && r.next() < 0.5;

    let sz = js_round(r.r(b.len[0], b.len[1])) as f64;
    let len_range = [sz, sz + 2.0];
    let d = r.r(b.d[0], b.d[1]);
    let hp = r.r(b.hp[0], b.hp[1]);
    let nose = r.r(b.nose[0], b.nose[1]);
    let back = r.r(0.48, 0.53);
    let ped = r.r(b.ped[0], b.ped[1]);
    let tail = *r.pick(b.tail);
    let dorsal_h = b.dorsal[2] * r.r(0.85, 1.2);
    let dorsal_style = if b.spiny && r.next() < 0.6 {
        FinStyle::Spiny
    } else {
        FinStyle::Soft
    };
    let anal_h = b.anal[2] * r.r(0.85, 1.15);
    let scales = r.next() < 0.3;

    let pat_params = GenPatParams {
        pat,
        pc,
        tail_c,
        n_bands,
        band_w,
        stripe_v,
        pseed,
        glow,
    };

    SpeciesSpec {
        id: format!("g{seed}"),
        generated: true,
        kind: FishKind::Normal,
        biomes: vec![biome_idx],
        len_range,
        d,
        hp,
        nose,
        back,
        ped,
        tail,
        dorsal: Some(FinSpec {
            t0: b.dorsal[0],
            t1: b.dorsal[1],
            height_ratio: dorsal_h,
            style: dorsal_style,
        }),
        dorsal2: None,
        anal: Some(FinSpec {
            t0: b.anal[0],
            t1: b.anal[1],
            height_ratio: anal_h,
            style: FinStyle::Soft,
        }),
        pect: b.pect,
        eye: b.eye,
        eye_t: None,
        scales,
        shine: false,
        lip: false,
        col: FishColors {
            back: base,
            flank,
            belly,
            fin: finc,
            edge,
        },
        pat: SpeciesPat::Generated(pat_params),
        glow: if glow {
            Some(GlowSpec {
                color: hex("#7affea"),
                r: 7.0,
                i: 0.3,
            })
        } else {
            None
        },
        night: if glow { 1.0 } else { 0.0 },
        puff: false,
        rare: false,
        school: if sz < 13.0 {
            [6, 16]
        } else if sz < 18.0 {
            [2, 6]
        } else {
            [1, 3]
        },
        speed: if sz < 13.0 { [9.0, 14.0] } else { [5.0, 10.0] },
        z: [0.8, 1.1],
        yr: [0.2, 0.8],
    }
}

fn eval_gen_pat(
    p: &GenPatParams,
    reg: FishRegion,
    t: f64,
    v: f64,
    x: usize,
    y: usize,
) -> Option<PatHit> {
    if p.glow
        && reg == FishRegion::Body
        && (v - 0.7).abs() < 0.08
        && t > 0.15
        && t < 0.85
        && (x & 1) != 0
    {
        return Some(PatHit::glow(hex("#7affea")));
    }
    if reg == FishRegion::Tail
        && let Some(tc) = p.tail_c
    {
        return Some(PatHit::solid(tc));
    }
    if reg != FishRegion::Body {
        return if matches!(p.pat, GenPatKind::Zebra | GenPatKind::Bands)
            && reg == FishRegion::Dorsal
            && v > 0.6
        {
            Some(PatHit::solid(p.pc))
        } else {
            None
        };
    }
    match p.pat {
        GenPatKind::Plain => None,
        GenPatKind::Bands => {
            for k in 0..p.n_bands {
                let c = 0.2 + 0.6 * (f64::from(k) + 0.5) / f64::from(p.n_bands);
                if (t - c).abs() < p.band_w {
                    return Some(PatHit::solid(p.pc));
                }
            }
            None
        }
        GenPatKind::Stripe => {
            if (v - p.stripe_v).abs() < 0.09 && t > 0.08 && t < 0.92 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Twin => {
            if ((v - 0.32).abs() < 0.06 || (v - 0.62).abs() < 0.06) && t > 0.1 && t < 0.9 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Spots => {
            if v < 0.85 && vn2(x as f64 * 0.5, y as f64 * 0.6, p.pseed) > 0.66 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Dots => {
            if (x + (y & 2)).is_multiple_of(3) && y.is_multiple_of(2) && v < 0.8 && t < 0.88 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Saddle => {
            let dt = (t - 0.5) / 0.18;
            let top = 0.48 - 0.22 * dt * dt;
            if v < top && dt.abs() < 1.0 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Split => {
            if t < 0.45 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Tailspot => {
            let dx = (t - 0.18) * 3.0;
            let dy = v - 0.45;
            let q = dx * dx + dy * dy;
            if q < 0.035 {
                Some(PatHit::solid(if q < 0.016 {
                    hex("#16121c")
                } else {
                    hex("#f6f2ea")
                }))
            } else {
                None
            }
        }
        GenPatKind::Mask => {
            if (t - 0.84).abs() < 0.05 && v < 0.85 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Zebra => {
            if ((t * 9.0 + v * 1.6) % 1.0) < 0.4 && t < 0.88 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Blotch => {
            if vn2(t * 5.0, v * 3.0, p.pseed) > 0.58 {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
        GenPatKind::Faded => {
            if v < 0.3 + 0.2 * t {
                Some(PatHit::solid(p.pc))
            } else {
                None
            }
        }
    }
}

#[inline]
fn eval_pat(
    pat: &SpeciesPat,
    reg: FishRegion,
    t: f64,
    v: f64,
    x: usize,
    y: usize,
    seed: u32,
) -> Option<PatHit> {
    match pat {
        SpeciesPat::None => None,
        SpeciesPat::Named(id) => eval_named_pat(*id, reg, t, v, x, y, seed),
        SpeciesPat::Generated(params) => eval_gen_pat(params, reg, t, v, x, y),
    }
}

// ---------------------------------------------------------------------------
// Fish rasterizer pipeline (`makeFish` & `makePuffed`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
#[inline]
fn set_fish_px(
    mat: &mut [u8],
    reg: &mut [f32],
    wd: usize,
    hd: usize,
    x: f64,
    y: f64,
    m: u8,
    t: f64,
    v: f64,
) {
    let xi = js_round(x);
    let yi = js_round(y);
    if xi < 0 || yi < 0 || xi >= wd as i32 || yi >= hd as i32 {
        return;
    }
    let i = (yi as usize) * wd + (xi as usize);
    mat[i] = m;
    reg[i * 2] = t as f32;
    reg[i * 2 + 1] = v as f32;
}

/// Rasterize a 4-frame directional swim animation for any named or generated
/// fish species (`makeFish` in `e3_fish.js`).
pub fn make_fish(sp: &SpeciesSpec, rng: &mut Rng, scale_mul: f64) -> FishSpriteSet {
    let scale = if scale_mul == 0.0 { 1.0 } else { scale_mul };
    let ltot = js_round(rng.r(sp.len_range[0], sp.len_range[1] + 0.99) * scale).max(8) as usize;
    let kind = sp.kind;
    let t_type = sp.tail.kind;
    let lt = if t_type == TailKind::None {
        0
    } else {
        js_round(ltot as f64 * sp.tail.len_share).max(2) as usize
    };
    let lb = ltot.saturating_sub(lt).max(1);
    let d = (sp.d * lb as f64).max(3.0);
    let tail_h = (d * sp.tail.height_ratio).max(3.0);
    let fin_up = sp
        .dorsal
        .map_or(0.0, |f| f.height_ratio * d)
        .max(if t_type == TailKind::Shark {
            tail_h * 0.8
        } else {
            tail_h / 2.0 - d / 2.0
        })
        .max(1.0);
    let fin_dn = sp
        .anal
        .map_or(0.0, |f| f.height_ratio * d)
        .max(sp.pect * d * 0.8)
        .max(tail_h / 2.0 - d / 2.0)
        .max(if kind == FishKind::Lion { d * 1.3 } else { 0.0 })
        .max(1.0);
    let pad_t = fin_up.ceil() as usize + 2;
    let pad_b = fin_dn.ceil() as usize + 2;
    let wd = ltot + if kind == FishKind::Barra { 3 } else { 1 };
    let hd = d.ceil() as usize + pad_t + pad_b + if kind == FishKind::Eel { 4 } else { 0 };
    let cy = pad_t as f64 + d * sp.back + if kind == FishKind::Eel { 2.0 } else { 0.0 };
    let seed = rng.ri(1, 1_000_000) as u32;
    let c_col = sp.col;
    let dither = d >= 12.0;
    let eye_r = js_round(d * sp.eye).max(1);
    let mut frames = Vec::with_capacity(4);

    let depth = |t: f64| -> f64 {
        let mut f = if t <= sp.hp {
            let s = t / sp.hp;
            sp.ped + (1.0 - sp.ped) * (s * PI / 2.0).sin().powf(0.85)
        } else {
            let s = (t - sp.hp) / (1.0 - sp.hp);
            sp.nose + (1.0 - sp.nose) * (1.0 - s.powf(2.2)).max(0.0).sqrt()
        };
        if kind == FishKind::Eel {
            f = if t < 0.15 {
                lerp(0.25, 1.0, t / 0.15)
            } else if t > 0.9 {
                lerp(1.0, 0.7, (t - 0.9) / 0.1)
            } else {
                1.0
            };
        }
        d * f
    };

    const TK_ARR: [f64; 4] = [1.0, 0.84, 0.64, 0.84];
    const TL_ARR: [f64; 4] = [1.0, 0.95, 0.88, 0.95];
    const PECT_SW: [f64; 4] = [0.0, 0.25, 0.45, 0.25];
    const LION_SW: [f64; 4] = [0.0, 0.1, 0.18, 0.1];

    for fr in 0..4 {
        let ph = (fr as f64) * PI / 2.0;
        // 1 body, 2 tail, 3 dorsal, 4 anal, 5 pect, 6 pelvic, 7 eye light,
        // 8 pupil, 9 dark line, 10 lure, 11 tooth, 12 iris, 13 gill
        let mut mat = vec![0u8; wd * hd];
        let mut reg = vec![0.0_f32; wd * hd * 2];
        let mut top = vec![-1.0_f64; wd + 4];
        let mut bot = vec![-1.0_f64; wd + 4];

        let amp = if kind == FishKind::Eel {
            1.3
        } else if d >= 9.0 {
            0.6
        } else {
            0.0
        };
        let bend = |t: f64| -> f64 {
            if kind == FishKind::Eel {
                amp * (t * 9.0 - ph).sin() * (1.0 - t * 0.7)
            } else {
                amp * ph.sin() * (1.0 - t) * (1.0 - t)
            }
        };

        let mut prev: Option<(i32, i32)> = None;
        for i in 0..lb {
            let t = (i as f64 + 0.5) / lb as f64;
            let x = lt + i;
            let dd = depth(t);
            let mid = cy + bend(t);
            let mut y0 = js_round(mid - dd * sp.back);
            let mut y1 = js_round(mid + dd * (1.0 - sp.back)) - 1;
            if y1 < y0 {
                y1 = y0;
            }
            if let Some((py0, py1)) = prev {
                if y0 > py1 {
                    y0 = py1;
                }
                if y1 < py0 {
                    y1 = py0;
                }
            }
            prev = Some((y0, y1));
            top[x] = f64::from(y0);
            bot[x] = f64::from(y1);
            for y in y0..=y1 {
                let v = (f64::from(y - y0) + 0.5) / f64::from(y1 - y0 + 1);
                set_fish_px(&mut mat, &mut reg, wd, hd, x as f64, f64::from(y), 1, t, v);
            }
        }
        if kind == FishKind::Barra {
            let x = lt + lb;
            let y = js_round(bot[x - 1]);
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                x as f64,
                f64::from(y),
                1,
                1.0,
                0.9,
            );
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                (x + 1) as f64,
                f64::from(y),
                1,
                1.0,
                0.9,
            );
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                x as f64,
                f64::from(y - 1),
                1,
                1.0,
                0.5,
            );
        }

        // Tail
        let tk = TK_ARR[fr];
        let tl = TL_ARR[fr];
        if lt > 0 {
            let cy0 = cy + bend(0.0);
            let ped_h = (bot[lt] - top[lt] + 1.0).max(1.0);
            let base = ped_h / 2.0;
            let span = js_round(lt as f64 * tl).max(1) as usize;
            let mut pr: Option<(i32, i32)> = None;
            for j in 0..span {
                let u = (j as f64 + 0.5) / span as f64;
                let x = lt as i32 - 1 - j as i32;
                let tc = cy0 + if d >= 9.0 { 0.5 * ph.sin() * u } else { 0.0 };
                let hh = tail_h / 2.0 * tk;
                let (up, dn) = match t_type {
                    TailKind::Fork => {
                        let r = base + (hh - base) * u.powf(0.8);
                        (r, r)
                    }
                    TailKind::Lunate => {
                        let r = base * (1.0 - u * 0.4) + (hh - base * 0.6) * u.powf(1.6);
                        (r, r)
                    }
                    TailKind::Round => {
                        let r =
                            base + (hh - base) * ((u * 1.25).min(1.0) * PI / 2.0).sin().powf(0.7);
                        let rr = if u > 0.62 {
                            r * (1.0 - ((u - 0.62) / 0.42).powi(2)).max(0.05).sqrt()
                        } else {
                            r
                        };
                        (rr, rr)
                    }
                    TailKind::Trunc => {
                        let r = base + (hh - base) * u.sqrt();
                        (r, r)
                    }
                    TailKind::Shark | TailKind::None => {
                        let dn = if u < 0.55 {
                            base + tail_h * 0.32 * tk * (u / 0.55 * PI * 0.75).sin()
                        } else {
                            base * (1.0 - u) + 0.5
                        };
                        (base, dn)
                    }
                };
                let mut y0 = js_round(tc - up);
                let mut y1 = js_round(tc + dn) - 1;
                if let Some((py0, py1)) = pr {
                    if y0 > py1 {
                        y0 = py1;
                    }
                    if y1 < py0 {
                        y1 = py0;
                    }
                }
                pr = Some((y0, y1));
                for y in y0..=y1 {
                    let dy = f64::from(y) + 0.5 - tc;
                    let v = clamp((dy + up) / (up + dn), 0.0, 1.0);
                    let mut notch = 0.0;
                    if t_type == TailKind::Fork && u > 0.35 {
                        notch = hh * 0.9 * ((u - 0.35) / 0.65).powf(1.15);
                    }
                    if t_type == TailKind::Lunate && u > 0.45 {
                        notch = hh * 0.82 * ((u - 0.45) / 0.55).powf(0.75);
                    }
                    if t_type == TailKind::Trunc && j == span - 1 && dy.abs() < hh * 0.25 {
                        notch = 99.0;
                    }
                    if notch != 0.0 && dy.abs() < notch {
                        continue;
                    }
                    set_fish_px(
                        &mut mat,
                        &mut reg,
                        wd,
                        hd,
                        f64::from(x),
                        f64::from(y),
                        2,
                        u,
                        v,
                    );
                }
            }
            if t_type == TailKind::Shark {
                for j in 0..span {
                    let u = (j as f64 + 0.5) / span as f64;
                    let x = lt as i32 - 1 - j as i32;
                    let y_t = cy0 - base - u.powf(1.25) * tail_h * 0.75 * tk;
                    let y_b = cy0 + base * 0.3 - u * tail_h * 0.2 * tk;
                    let ya = js_round(y_t);
                    let yb = js_round(y_t.max(y_b));
                    let denom = (y_b - y_t).max(1.0);
                    for y in ya..=yb {
                        set_fish_px(
                            &mut mat,
                            &mut reg,
                            wd,
                            hd,
                            f64::from(x),
                            f64::from(y),
                            2,
                            u,
                            (f64::from(y) - y_t) / denom,
                        );
                    }
                }
            }
        }

        // Dorsal / anal fins sitting on the outline, swept back
        let draw_fin =
            |mat: &mut [u8], reg: &mut [f32], spec: FinSpec, up: bool, m: u8, sweep: f64| {
                let h = spec.height_ratio * d;
                let x0 = lt as i32 + (spec.t0 * lb as f64).floor() as i32;
                let x1 = lt as i32 + (spec.t1 * lb as f64).ceil() as i32 - 1;
                let span_x = (x1 - x0 + 1).max(1) as f64;
                for x in x0..=x1 {
                    if x < 0 || (x as usize) >= wd || top[x as usize] < 0.0 {
                        continue;
                    }
                    let s = (f64::from(x - x0) + 0.5) / span_x;
                    let fh = match spec.style {
                        FinStyle::Tri => {
                            h * if s < 0.62 {
                                (s / 0.62).powf(0.9)
                            } else {
                                ((1.0 - s) / 0.38).powf(1.2)
                            }
                        }
                        FinStyle::Spiny => {
                            h * (0.55 + 0.45 * ((s * 1.15).min(1.0) * PI).sin())
                                * if s < 0.08 { s / 0.08 } else { 1.0 }
                        }
                        FinStyle::Soft => h * (PI * (s * 1.05).min(1.0)).sin().powf(0.55),
                    };
                    let n = js_round(fh);
                    let n_denom = n.max(1) as f64;
                    for k in 1..=n {
                        if spec.style == FinStyle::Spiny
                            && f64::from(k) > f64::from(n) * 0.62
                            && (x & 1) != 0
                        {
                            continue;
                        }
                        let xx = x - js_round(f64::from(k) * sweep);
                        let y = if up {
                            top[x as usize] - f64::from(k)
                        } else {
                            bot[x as usize] + f64::from(k)
                        };
                        set_fish_px(
                            mat,
                            reg,
                            wd,
                            hd,
                            f64::from(xx),
                            y,
                            m,
                            s,
                            f64::from(k) / n_denom,
                        );
                    }
                }
            };

        if let Some(dorsal) = sp.dorsal {
            let sweep = if dorsal.style == FinStyle::Tri {
                0.55
            } else {
                0.3
            };
            draw_fin(&mut mat, &mut reg, dorsal, true, 3, sweep);
        }
        if let Some([t0, t1, hr]) = sp.dorsal2 {
            draw_fin(
                &mut mat,
                &mut reg,
                FinSpec {
                    t0,
                    t1,
                    height_ratio: hr,
                    style: FinStyle::Tri,
                },
                true,
                3,
                0.4,
            );
        }
        if let Some(anal) = sp.anal {
            draw_fin(&mut mat, &mut reg, anal, false, 4, 0.35);
        }
        if kind == FishKind::Shark {
            draw_fin(
                &mut mat,
                &mut reg,
                FinSpec {
                    t0: 0.6,
                    t1: 0.66,
                    height_ratio: 0.0,
                    style: FinStyle::Tri,
                },
                false,
                4,
                0.4,
            );
        }
        if kind != FishKind::Eel && kind != FishKind::Shark && d >= 5.0 {
            let x = (lt as i32 + js_round(0.6 * lb as f64)).clamp(0, wd as i32 - 1) as usize;
            let n = js_round(d * 0.22).max(1);
            for k in 1..=n {
                let w_max = js_round(f64::from(n - k + 1) * 0.7).max(1);
                for w in 0..w_max {
                    set_fish_px(
                        &mut mat,
                        &mut reg,
                        wd,
                        hd,
                        f64::from(x as i32 - w - js_round(f64::from(k) * 0.6)),
                        bot[x] + f64::from(k),
                        6,
                        0.5,
                        f64::from(k) / f64::from(n),
                    );
                }
            }
        }

        // Pectoral fin: a paddle behind the gill, flapping
        if sp.pect > 0.0 && kind != FishKind::Lion {
            let x0 = (lt as i32 + js_round(lb as f64 * 0.7)).clamp(0, wd as i32 - 1) as usize;
            let y0 = lerp(
                top[x0],
                bot[x0],
                if kind == FishKind::Shark { 0.72 } else { 0.58 },
            );
            let len = (sp.pect * d).max(2.0);
            let ang = (if kind == FishKind::Shark { 0.7 } else { 0.5 })
                + PECT_SW[fr] * if kind == FishKind::Shark { 0.3 } else { 1.0 };
            let n = (len * 1.5).ceil() as usize;
            for k in 0..=n {
                let u = k as f64 / n as f64;
                let px = x0 as f64 - ang.cos() * len * u;
                let py = y0 + ang.sin() * len * u;
                let th = ((if kind == FishKind::Shark { 1.3 } else { 0.9 })
                    * (PI * (0.15 + u).min(1.0)).sin()
                    * len
                    * 0.22)
                    .max(0.5);
                let lim = th.ceil() as i32;
                for o in -lim..=lim {
                    if f64::from(o.abs()) > th {
                        continue;
                    }
                    set_fish_px(
                        &mut mat,
                        &mut reg,
                        wd,
                        hd,
                        px + ang.sin() * f64::from(o),
                        py + ang.cos() * f64::from(o),
                        5,
                        u,
                        f64::from(o.abs()) / (th + 0.01),
                    );
                }
            }
        }

        // Lionfish: two wide fans of striped rays
        if kind == FishKind::Lion {
            let x0 = (lt as i32 + js_round(lb as f64 * 0.66)).clamp(0, wd as i32 - 1) as usize;
            let y0 = lerp(top[x0], bot[x0], 0.62);
            let fan = d * 1.25;
            let sw = LION_SW[fr];
            for r in 0..9 {
                let a = 0.15 + (r as f64) * 0.17 + sw;
                let len = fan * (0.65 + 0.35 * ((r as f64) / 8.0 * PI).sin());
                let n = (len * 1.4).ceil() as usize;
                for k in 1..=n {
                    let u = k as f64 / n as f64;
                    set_fish_px(
                        &mut mat,
                        &mut reg,
                        wd,
                        hd,
                        x0 as f64 - a.cos() * len * u,
                        y0 + a.sin() * len * u,
                        5,
                        u,
                        0.0,
                    );
                    if r < 8 && u < 0.72 {
                        set_fish_px(
                            &mut mat,
                            &mut reg,
                            wd,
                            hd,
                            x0 as f64 - (a + 0.085).cos() * len * u * 0.92,
                            y0 + (a + 0.085).sin() * len * u * 0.92,
                            5,
                            u,
                            1.0,
                        );
                    }
                }
            }
        }

        // Anglerfish: a lure on a bent stalk and wide toothy mouth
        if kind == FishKind::Angler {
            let bx = (lt as i32 + js_round(lb as f64 * 0.84)).clamp(0, wd as i32 - 1) as usize;
            let mut x = bx as f64;
            let mut y = top[bx] - 1.0;
            let steps = js_round(d * 0.55).max(0);
            for k in 0..steps {
                set_fish_px(&mut mat, &mut reg, wd, hd, x, y, 9, 0.0, 0.0);
                y -= 1.0;
                if f64::from(k) > d * 0.25 {
                    x += 1.0;
                }
            }
            set_fish_px(&mut mat, &mut reg, wd, hd, x + 1.0, y, 10, 0.0, 0.0);
            set_fish_px(&mut mat, &mut reg, wd, hd, x + 1.0, y - 1.0, 10, 0.0, 0.0);
            set_fish_px(&mut mat, &mut reg, wd, hd, x + 2.0, y, 10, 0.0, 0.0);
            set_fish_px(&mut mat, &mut reg, wd, hd, x + 2.0, y - 1.0, 10, 0.0, 0.0);
            let nose_x = lt + lb - 1;
            let my = js_round(lerp(top[nose_x], bot[nose_x], 0.58));
            let i0 = js_round(lb as f64 * 0.72).max(0) as usize;
            for i in i0..lb {
                let xx = (lt + i) as f64;
                let yy = f64::from(my + js_round((lb - i) as f64 * 0.12));
                set_fish_px(&mut mat, &mut reg, wd, hd, xx, yy, 9, 0.0, 0.0);
                if i % 2 == 0 {
                    set_fish_px(&mut mat, &mut reg, wd, hd, xx, yy + 1.0, 11, 0.0, 0.0);
                }
                if i % 3 == 1 {
                    set_fish_px(&mut mat, &mut reg, wd, hd, xx, yy - 1.0, 11, 0.0, 0.0);
                }
            }
        }

        // Eye, gill, mouth
        let eye_t = sp.eye_t.unwrap_or(match kind {
            FishKind::Shark => 0.88,
            FishKind::Eel => 0.93,
            FishKind::Angler => 0.8,
            _ => 0.84,
        });
        let ex = (lt as i32 + js_round(lb as f64 * eye_t)).clamp(0, (lt + lb - 1) as i32);
        let ey = js_round(lerp(
            top[ex as usize],
            bot[ex as usize],
            if kind == FishKind::Angler { 0.26 } else { 0.38 },
        ));
        if eye_r <= 1 {
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                f64::from(ex),
                f64::from(ey),
                8,
                0.0,
                0.0,
            );
        } else if eye_r == 2 {
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                f64::from(ex),
                f64::from(ey),
                8,
                0.0,
                0.0,
            );
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                f64::from(ex - 1),
                f64::from(ey),
                8,
                0.0,
                0.0,
            );
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                f64::from(ex),
                f64::from(ey - 1),
                7,
                0.0,
                0.0,
            );
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                f64::from(ex - 1),
                f64::from(ey - 1),
                8,
                0.0,
                0.0,
            );
        } else {
            let r = f64::from(eye_r) / 2.0;
            let lim = r.ceil() as i32;
            for dy in -lim..=lim {
                for dx in -lim..=lim {
                    let q = f64::from(dx * dx + dy * dy) / (r * r);
                    if q > 1.05 {
                        continue;
                    }
                    set_fish_px(
                        &mut mat,
                        &mut reg,
                        wd,
                        hd,
                        f64::from(ex + dx),
                        f64::from(ey + dy),
                        if q < 0.38 { 8 } else { 12 },
                        0.0,
                        0.0,
                    );
                }
            }
            set_fish_px(
                &mut mat,
                &mut reg,
                wd,
                hd,
                f64::from(ex + js_round(r * 0.4)),
                f64::from(ey - js_round(r * 0.4)),
                7,
                0.0,
                0.0,
            );
        }

        if d >= 9.0 && kind != FishKind::Eel {
            let gx = ex - eye_r - js_round(d * 0.18).max(2);
            if gx >= 0 && (gx as usize) < wd && top[gx as usize] >= 0.0 {
                let tg = top[gx as usize];
                let bg = bot[gx as usize];
                let y0 = js_round(lerp(tg, bg, 0.22));
                let y1 = js_round(lerp(tg, bg, 0.8));
                for y in y0..=y1 {
                    let v = (f64::from(y) - tg) / (bg - tg + 1.0);
                    let xx = gx + js_round(-(v - 0.5).powi(2) * 4.0);
                    if y >= 0
                        && y < hd as i32
                        && xx >= 0
                        && xx < wd as i32
                        && mat[(y as usize) * wd + (xx as usize)] == 1
                    {
                        set_fish_px(
                            &mut mat,
                            &mut reg,
                            wd,
                            hd,
                            f64::from(xx),
                            f64::from(y),
                            13,
                            0.0,
                            v,
                        );
                    }
                }
            }
            if kind == FishKind::Shark {
                for k in 1..=3 {
                    let xx = gx - k * 2;
                    if xx < 0 || (xx as usize) >= wd || top[xx as usize] < 0.0 {
                        continue;
                    }
                    let y0 = js_round(lerp(top[xx as usize], bot[xx as usize], 0.35));
                    let y1 = js_round(lerp(top[xx as usize], bot[xx as usize], 0.62));
                    for y in y0..=y1 {
                        if y >= 0 && y < hd as i32 && mat[(y as usize) * wd + (xx as usize)] == 1 {
                            set_fish_px(
                                &mut mat,
                                &mut reg,
                                wd,
                                hd,
                                f64::from(xx),
                                f64::from(y),
                                13,
                                0.0,
                                0.5,
                            );
                        }
                    }
                }
            }
        }

        if d >= 6.0 && kind != FishKind::Angler {
            let nx = lt + lb - 1;
            let my = js_round(lerp(top[nx], bot[nx], 0.66));
            if my >= 0 && my < hd as i32 && nx < wd {
                let myu = my as usize;
                if mat[myu * wd + nx] == 1 {
                    set_fish_px(
                        &mut mat,
                        &mut reg,
                        wd,
                        hd,
                        nx as f64,
                        f64::from(my),
                        9,
                        0.0,
                        0.0,
                    );
                }
                if sp.lip && nx >= 1 && mat[myu * wd + nx - 1] == 1 {
                    set_fish_px(
                        &mut mat,
                        &mut reg,
                        wd,
                        hd,
                        (nx - 1) as f64,
                        f64::from(my),
                        9,
                        0.0,
                        0.0,
                    );
                }
            }
        }

        // Color & shading pass
        let mut s = Spr::new(wd, hd);
        let mut s_lit = vec![0u8; wd * hd];
        let mut s_fa = vec![0u8; wd * hd];

        for y in 0..hd {
            for x in 0..wd {
                let i = y * wd + x;
                let m = mat[i];
                if m == 0 {
                    continue;
                }
                let t = f64::from(reg[i * 2]);
                let v = f64::from(reg[i * 2 + 1]);
                let mut c = 0u32;
                let mut l = 0.55;
                let mut lit = 0u8;
                let mut fa = 0u8;

                if m == 1 {
                    c = if v < 0.38 {
                        mixc(c_col.back, c_col.flank, sstep(0.05, 0.38, v))
                    } else if v < 0.62 {
                        c_col.flank
                    } else {
                        mixc(c_col.flank, c_col.belly, sstep(0.6, 0.85, v))
                    };
                    if let Some(hit) = eval_pat(&sp.pat, FishRegion::Body, t, v, x, y, seed) {
                        c = hit.color;
                        if hit.lit {
                            lit = 255;
                        }
                    }
                    l = 0.84 - 0.6 * v.powf(1.1) + if t > 0.72 { 0.04 } else { 0.0 }
                        - if t < 0.12 { 0.06 } else { 0.0 };
                    if v < 0.12 && t > 0.2 && t < 0.95 {
                        l += 0.1;
                    }
                    if sp.scales
                        && d >= 8.0
                        && v > 0.2
                        && v < 0.8
                        && t > 0.12
                        && t < 0.78
                        && ((x + ((y >> 1) & 1) * 2) & 3) == 0
                        && (y & 1) == 0
                    {
                        l -= 0.14;
                    }
                    if sp.shine && v > 0.24 && v < 0.34 {
                        l += 0.05;
                    }
                    l = quant_l(l, x, y, dither);
                } else if (2..=6).contains(&m) {
                    let region = match m {
                        2 => FishRegion::Tail,
                        3 => FishRegion::Dorsal,
                        4 => FishRegion::Anal,
                        5 => FishRegion::Pect,
                        _ => FishRegion::Pelvic,
                    };
                    c = c_col.fin;
                    if let Some(hit) = eval_pat(&sp.pat, region, t, v, x, y, seed) {
                        c = hit.color;
                        if hit.lit {
                            lit = 255;
                        }
                    }
                    if m != 5 && v > 0.82 && c_col.edge != 0 {
                        c = mixc(c, c_col.edge, 0.65);
                    }
                    l = 0.62 - if m == 2 { (v - 0.5).abs() * 0.1 } else { 0.0 };
                    if (m == 2 && (y & 1) != 0)
                        || ((m == 3 || m == 4) && (x % 3 == 0))
                        || (m == 5 && v > 0.55 && kind != FishKind::Lion)
                    {
                        l -= 0.16;
                    }
                    fa = if m == 2 { 40 } else { 70 };
                    if kind == FishKind::Lion && m == 5 {
                        if (v - 1.0).abs() < 1e-6 {
                            c = mixc(c_col.fin, 0xFFFF_FFFF, 0.2);
                            fa = 130;
                            l = 0.62;
                        } else {
                            c = if (((t * 6.0) as i32) % 2) != 0 {
                                hex("#b03a30")
                            } else {
                                hex("#f0e0d4")
                            };
                            fa = 20;
                            l = 0.6;
                        }
                    }
                    l = quant_l(l, x, y, false);
                } else if m == 7 {
                    c = hex("#ffffff");
                } else if m == 8 {
                    c = hex("#0e0a16");
                } else if m == 12 {
                    c = mixc(c_col.flank, hex("#f8e8a0"), 0.55);
                    l = 0.62;
                } else if m == 9 {
                    c = mixc(c_col.back, hex("#120c1c"), 0.7);
                } else if m == 13 {
                    c = mixc(c_col.flank, hex("#120c1c"), 0.32);
                    l = quant_l(0.62 - 0.6 * v, x, y, false);
                } else if m == 10 {
                    c = hex("#efffb0");
                    lit = 255;
                } else if m == 11 {
                    c = hex("#f4f0e8");
                }

                s.px[i] = shade_c(c, l);
                s_lit[i] = lit;
                s_fa[i] = fa;
            }
        }
        s.lit = Some(s_lit);
        s.fa = Some(s_fa);
        let cy_i = js_round(cy).clamp(0, hd as i32 - 1);
        keep_connected(&mut s, lt + (lb >> 1), cy_i as usize);
        s.cy = Some(cy_i);
        frames.push(selout(&s));
    }

    let left = flip_all(&frames);
    let w = frames[0].w;
    let h = frames[0].h;
    FishSpriteSet {
        right: frames,
        left,
        w,
        h,
        len: ltot,
        ht: js_round(d).max(1) as usize,
        lum: sp.glow.is_some(),
    }
}

/// Inflated spiny pufferfish sprite pair swapped in on strong beats
/// (`makePuffed` in `e3_fish.js`).
pub fn make_puffed(sp: &SpeciesSpec, size: usize) -> PuffedSpritePair {
    let r = size.max(1);
    let w = r * 2 + 5;
    let h = r * 2 + 5;
    let mut s = Spr::new(w, h);
    let s_lit = vec![0u8; w * h];
    let s_fa = vec![0u8; w * h];
    let cx = w as f64 / 2.0;
    let cy = h as f64 / 2.0;
    let rf = r as f64;
    let c_col = sp.col;

    for y in 0..h {
        for x in 0..w {
            let dx = (x as f64 + 0.5 - cx) / rf;
            let dy = (y as f64 + 0.5 - cy) / rf;
            let q = dx * dx + dy * dy;
            let mut c: Option<u32> = None;
            let mut l = 0.55;
            if q <= 1.0 {
                let v = (dy + 1.0) / 2.0;
                let mut col = if v < 0.55 {
                    mixc(c_col.back, c_col.flank, v / 0.55)
                } else {
                    mixc(c_col.flank, c_col.belly, sstep(0.55, 0.8, v))
                };
                if v < 0.6 && hash2(x as i32, y as i32, 77) < 0.14 && ((x + y) & 1) == 0 {
                    col = hex("#4a3a1a");
                }
                c = Some(col);
                l = quant_l(
                    0.9 - 0.62 * v - 0.09 * dx - if q > 0.82 { 0.1 } else { 0.0 },
                    x,
                    y,
                    false,
                );
            } else if q <= 1.35 {
                let a = dy.atan2(dx);
                if (a * 7.0).sin().abs() > 0.82 {
                    c = Some(c_col.fin);
                    l = 0.5;
                }
            }
            if let Some(col) = c {
                s.px[y * w + x] = shade_c(col, l);
            }
        }
    }
    s.lit = Some(s_lit);
    s.fa = Some(s_fa);

    let ex = js_round(cx + rf * 0.5);
    let ey = js_round(cy - rf * 0.2);
    if ex >= 1 && (ex as usize) < w && ey >= 1 && (ey as usize) < h {
        let exu = ex as usize;
        let eyu = ey as usize;
        s.px[eyu * w + exu] = hex("#0e0a16");
        s.px[eyu * w + exu - 1] = hex("#0e0a16");
        s.px[(eyu - 1) * w + exu - 1] = hex("#0e0a16");
        s.px[(eyu - 1) * w + exu] = hex("#ffffff");
    }
    let right = selout(&s);
    let left = flip_spr(&right);
    PuffedSpritePair { right, left }
}

// ---------------------------------------------------------------------------
// 10 Jellyfish archetypes (`JELLY_KINDS` & `CREATURES.jelly`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum JellyShape {
    Dome,
    Bell,
    Cap,
    Saucer,
    Lobed,
}

#[derive(Clone, Copy)]
struct JellyKindSpec {
    bw: [i32; 2],
    hr: f64,
    fringe: Option<[i32; 2]>,
    long: usize,
    arms: usize,
    arm_l: f64,
    arm_w: f64,
    grad: Option<GradId>,
    shape: JellyShape,
}

fn jelly_kind_spec(kind: JellyKind) -> JellyKindSpec {
    match kind {
        JellyKind::Moon => JellyKindSpec {
            bw: [16, 22],
            hr: 0.42,
            fringe: Some([3, 6]),
            long: 0,
            arms: 4,
            arm_l: 1.3,
            arm_w: 2.0,
            grad: None,
            shape: JellyShape::Dome,
        },
        JellyKind::Barrel => JellyKindSpec {
            bw: [16, 22],
            hr: 0.68,
            fringe: None,
            long: 0,
            arms: 8,
            arm_l: 1.15,
            arm_w: 3.0,
            grad: Some(GradId::Bio),
            shape: JellyShape::Dome,
        },
        JellyKind::Nettle => JellyKindSpec {
            bw: [13, 18],
            hr: 0.62,
            fringe: None,
            long: 7,
            arms: 3,
            arm_l: 1.6,
            arm_w: 2.0,
            grad: Some(GradId::Ember),
            shape: JellyShape::Dome,
        },
        JellyKind::Egg => JellyKindSpec {
            bw: [18, 24],
            hr: 0.36,
            fringe: Some([2, 3]),
            long: 0,
            arms: 6,
            arm_l: 2.0,
            arm_w: 2.0,
            grad: Some(GradId::Gold),
            shape: JellyShape::Dome,
        },
        JellyKind::Comb => JellyKindSpec {
            bw: [8, 12],
            hr: 1.0,
            fringe: None,
            long: 0,
            arms: 0,
            arm_l: 0.0,
            arm_w: 0.0,
            grad: Some(GradId::Bio),
            shape: JellyShape::Dome,
        },
        JellyKind::Blue => JellyKindSpec {
            bw: [10, 14],
            hr: 0.55,
            fringe: Some([2, 4]),
            long: 0,
            arms: 4,
            arm_l: 1.1,
            arm_w: 1.0,
            grad: Some(GradId::Lure),
            shape: JellyShape::Dome,
        },
        JellyKind::Lantern => JellyKindSpec {
            bw: [9, 13],
            hr: 1.15,
            fringe: None,
            long: 4,
            arms: 2,
            arm_l: 1.0,
            arm_w: 1.0,
            grad: Some(GradId::Rose),
            shape: JellyShape::Bell,
        },
        JellyKind::Cap => JellyKindSpec {
            bw: [12, 16],
            hr: 0.85,
            fringe: Some([4, 8]),
            long: 0,
            arms: 2,
            arm_l: 1.4,
            arm_w: 2.0,
            grad: Some(GradId::Bio),
            shape: JellyShape::Cap,
        },
        JellyKind::Saucer => JellyKindSpec {
            bw: [22, 28],
            hr: 0.4,
            fringe: Some([5, 10]),
            long: 0,
            arms: 3,
            arm_l: 1.6,
            arm_w: 2.0,
            grad: Some(GradId::Berry),
            shape: JellyShape::Saucer,
        },
        JellyKind::Lion => JellyKindSpec {
            bw: [18, 24],
            hr: 0.5,
            fringe: None,
            long: 11,
            arms: 5,
            arm_l: 1.5,
            arm_w: 2.0,
            grad: Some(GradId::Ember),
            shape: JellyShape::Lobed,
        },
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn jelly_put(
    px: &mut [u32],
    fa_buf: &mut [u8],
    lit_buf: &mut [u8],
    w: usize,
    h: usize,
    x: f64,
    y: f64,
    col: u32,
    fa: u8,
    lit: u8,
) {
    let xi = js_round(x);
    let yi = js_round(y);
    if xi < 0 || yi < 0 || xi >= w as i32 || yi >= h as i32 {
        return;
    }
    let i = (yi as usize) * w + (xi as usize);
    px[i] = col;
    fa_buf[i] = fa;
    lit_buf[i] = lit;
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn jelly_over(
    px: &mut [u32],
    fa_buf: &mut [u8],
    lit_buf: &mut [u8],
    w: usize,
    h: usize,
    x: f64,
    y: f64,
    col: u32,
    fa: u8,
    lit: u8,
) {
    let xi = js_round(x);
    let yi = js_round(y);
    if xi < 0 || yi < 0 || xi >= w as i32 || yi >= h as i32 {
        return;
    }
    let i = (yi as usize) * w + (xi as usize);
    if px[i] != 0 {
        px[i] = mixc(px[i], col, 0.55);
        fa_buf[i] = fa_buf[i].min(fa);
        lit_buf[i] = lit_buf[i].max(lit);
    } else {
        px[i] = col;
        fa_buf[i] = fa;
        lit_buf[i] = lit;
    }
}

/// Generate a 6-frame pulsing jellyfish sprite set (`CREATURES.jelly` in `e3_fish.js`).
pub fn make_jelly(rng: &mut Rng, hue: f64, kind: Option<JellyKind>) -> JellySpriteSet {
    let kind = kind.unwrap_or_else(|| *rng.pick(&JellyKind::ALL));
    let k_spec = jelly_kind_spec(kind);
    let bw = rng.ri(k_spec.bw[0], k_spec.bw[1]) as usize;
    let bh = js_round(bw as f64 * k_spec.hr).max(4) as usize;
    let arm_len = js_round(
        bh as f64 * k_spec.arm_l
            + if kind == JellyKind::Nettle {
                bw as f64 * 0.6
            } else {
                0.0
            },
    )
    .max(0) as usize;
    let long_len = if k_spec.long > 0 {
        js_round(bw as f64 * 1.9).max(0) as usize
    } else {
        0
    };
    let fr0 = k_spec.fringe.map_or(0, |f| f[1] as usize);
    let w = bw + 14;
    let h = js_round(4.0 + bh as f64 * 1.35 + arm_len.max(long_len).max(fr0) as f64 + 4.0) as usize;
    let sh = k_spec.shape;

    let (body, rim, inner, gon, arm, arm_hi, tent) = match kind {
        JellyKind::Moon => (
            hsl(hue, 0.3, 0.84),
            hsl(hue, 0.45, 0.93),
            hsl(hue, 0.35, 0.74),
            hsl(hue + 20.0, 0.7, 0.74),
            hsl(hue, 0.35, 0.86),
            hsl(hue, 0.3, 0.95),
            hsl(hue, 0.4, 0.9),
        ),
        JellyKind::Barrel => {
            let r = hsl(250.0, 0.45, 0.5);
            (
                hsl(205.0, 0.35, 0.86),
                r,
                hsl(205.0, 0.3, 0.76),
                hsl(250.0, 0.4, 0.62),
                hsl(40.0, 0.25, 0.9),
                hsl(40.0, 0.2, 0.97),
                r,
            )
        }
        JellyKind::Nettle => (
            hsl(28.0, 0.7, 0.66),
            hsl(18.0, 0.75, 0.5),
            hsl(30.0, 0.6, 0.78),
            hsl(12.0, 0.7, 0.42),
            hsl(34.0, 0.45, 0.88),
            hsl(40.0, 0.4, 0.95),
            hsl(16.0, 0.7, 0.58),
        ),
        JellyKind::Egg => (
            hsl(48.0, 0.35, 0.9),
            hsl(45.0, 0.3, 0.96),
            hsl(48.0, 0.3, 0.82),
            hsl(42.0, 0.92, 0.58),
            hsl(280.0, 0.35, 0.72),
            hsl(48.0, 0.7, 0.78),
            hsl(48.0, 0.3, 0.9),
        ),
        JellyKind::Comb => (
            hsl(195.0, 0.35, 0.86),
            hsl(195.0, 0.4, 0.94),
            hsl(195.0, 0.3, 0.78),
            0,
            0,
            0,
            0,
        ),
        JellyKind::Lantern => (
            hsl(350.0, 0.5, 0.74),
            hsl(345.0, 0.6, 0.88),
            hsl(355.0, 0.45, 0.62),
            hsl(28.0, 0.9, 0.64),
            hsl(350.0, 0.4, 0.84),
            hsl(20.0, 0.7, 0.86),
            hsl(345.0, 0.5, 0.82),
        ),
        JellyKind::Cap => (
            hsl(170.0, 0.38, 0.78),
            hsl(165.0, 0.5, 0.9),
            hsl(178.0, 0.4, 0.64),
            hsl(150.0, 0.65, 0.6),
            hsl(168.0, 0.35, 0.84),
            hsl(160.0, 0.4, 0.94),
            hsl(165.0, 0.45, 0.86),
        ),
        JellyKind::Saucer => (
            hsl(290.0, 0.38, 0.84),
            hsl(300.0, 0.5, 0.93),
            hsl(285.0, 0.35, 0.72),
            hsl(320.0, 0.7, 0.68),
            hsl(295.0, 0.35, 0.86),
            hsl(310.0, 0.4, 0.94),
            hsl(300.0, 0.45, 0.88),
        ),
        JellyKind::Lion => (
            hsl(22.0, 0.62, 0.64),
            hsl(32.0, 0.7, 0.8),
            hsl(14.0, 0.6, 0.52),
            hsl(8.0, 0.65, 0.42),
            hsl(30.0, 0.5, 0.8),
            hsl(36.0, 0.55, 0.9),
            hsl(26.0, 0.6, 0.72),
        ),
        JellyKind::Blue => (
            hsl(222.0, 0.7, 0.66),
            hsl(215.0, 0.7, 0.84),
            hsl(228.0, 0.6, 0.56),
            hsl(260.0, 0.7, 0.6),
            hsl(220.0, 0.6, 0.74),
            hsl(210.0, 0.6, 0.88),
            hsl(215.0, 0.6, 0.8),
        ),
    };

    let mut frames = Vec::with_capacity(6);
    for f in 0..6 {
        let ph = (f as f64) / 6.0 * PI * 2.0;
        let c = (ph.sin() + 1.0) / 2.0;
        let sx = 1.0 - 0.13 * c;
        let sy = 1.0 + 0.12 * c;
        let mut s = Spr::new(w, h);
        let mut s_lit = vec![0u8; w * h];
        let mut s_fa = vec![0u8; w * h];

        let cx = w as f64 / 2.0;
        let hw = bw as f64 / 2.0 * sx;
        let bh_s = bh as f64 * sy;
        let base = js_round(3.0 + bh_s) as f64;
        let conc = if kind == JellyKind::Comb { 0.0 } else { 0.22 };

        let top_y = |x: i32| -> Option<f64> {
            let dx = (f64::from(x) + 0.5 - cx) / hw;
            let ax = dx.abs();
            if ax > 1.0 {
                return None;
            }
            Some(match sh {
                JellyShape::Bell => base - bh_s * (1.0 - ax.powf(3.2)).powf(0.5),
                JellyShape::Cap => {
                    base - bh_s
                        * (0.7 * (1.0 - dx * dx).powf(0.6)
                            + 0.3 * (1.0 - ax * 2.6).max(0.0).powf(0.8))
                }
                JellyShape::Saucer => {
                    base - bh_s
                        * (0.3 * (1.0 - dx * dx).powf(0.35)
                            + 0.7 * (1.0 - (dx / 0.4).powi(2)).max(0.0).powf(0.6))
                }
                JellyShape::Dome | JellyShape::Lobed => {
                    let e = if kind == JellyKind::Comb {
                        0.5
                    } else if matches!(kind, JellyKind::Moon | JellyKind::Egg)
                        || sh == JellyShape::Lobed
                    {
                        0.62
                    } else {
                        0.5
                    };
                    base - bh_s * (1.0 - dx * dx).powf(e)
                }
            })
        };

        let bot_y = |x: i32| -> f64 {
            let dx = (f64::from(x) + 0.5 - cx) / hw;
            if kind == JellyKind::Comb {
                return base + bh_s * 0.45 * (1.0 - dx * dx).max(0.0).sqrt();
            }
            if sh == JellyShape::Bell {
                return base + bh_s * 0.06 * (1.0 - dx * dx);
            }
            if sh == JellyShape::Lobed {
                return base - bh_s * conc * (1.0 - dx * dx)
                    + bh_s
                        * 0.32
                        * ((dx + 1.0) * PI * 2.0 + (f as f64) * 0.15)
                            .sin()
                            .abs()
                            .powf(0.7);
            }
            base - bh_s * conc * (1.0 - dx * dx)
        };

        // 1. Oral arms rooted inside the bell under its center
        let root_y = base - bh_s * (conc + 0.18);
        for a in 0..k_spec.arms {
            let u = if k_spec.arms == 1 {
                0.0
            } else {
                a as f64 / (k_spec.arms - 1) as f64 - 0.5
            };
            let ax0 = cx + u * hw * if kind == JellyKind::Barrel { 0.9 } else { 0.6 };
            let len = arm_len as f64 * (0.8 + 0.2 * ((a as f64) * 2.1 + 1.0).sin());
            let mut px = ax0;
            let k_lim = len.ceil() as usize;
            for k in 0..k_lim {
                if (k as f64) >= len {
                    break;
                }
                let tt = k as f64 / len;
                let sway =
                    (k as f64 * 0.3 - ph + a as f64 * 1.3).sin() * (0.4 + tt * 2.2) + u * tt * 3.0;
                let x = ax0 + sway;
                let y = root_y + k as f64;
                let arm_w = js_round(
                    k_spec.arm_w
                        * (1.0 - tt * 0.6)
                        * if kind == JellyKind::Barrel {
                            1.0 + 0.5 * (k as f64 * 1.3 + a as f64).sin()
                        } else {
                            1.0
                        },
                )
                .max(1) as usize;
                let fa = (70.0 + tt * 140.0).min(210.0) as u8;
                let arm_lit = if kind == JellyKind::Blue { 120 } else { 50 };
                for q in 0..arm_w {
                    let xx = x + q as f64 - (arm_w - 1) as f64 / 2.0;
                    let frill = match kind {
                        JellyKind::Moon | JellyKind::Nettle => (k + q + a) % 3 == 0,
                        JellyKind::Barrel => (k * 3 + q) % 4 == 0,
                        _ => false,
                    };
                    jelly_put(
                        &mut s.px,
                        &mut s_fa,
                        &mut s_lit,
                        w,
                        h,
                        xx,
                        y,
                        if frill { arm_hi } else { arm },
                        fa,
                        arm_lit,
                    );
                }
                if kind == JellyKind::Barrel && k % 3 == 1 {
                    let dx_off = if a % 2 != 0 {
                        arm_w as f64
                    } else {
                        -(arm_w as f64)
                    };
                    jelly_put(
                        &mut s.px,
                        &mut s_fa,
                        &mut s_lit,
                        w,
                        h,
                        x + dx_off,
                        y,
                        arm_hi,
                        fa.saturating_add(20),
                        40,
                    );
                }
                if kind == JellyKind::Egg && k % 4 == 3 {
                    jelly_put(
                        &mut s.px,
                        &mut s_fa,
                        &mut s_lit,
                        w,
                        h,
                        x,
                        y,
                        arm_hi,
                        fa.saturating_sub(20),
                        60,
                    );
                }
                px = x;
            }
            if kind == JellyKind::Egg {
                jelly_put(
                    &mut s.px,
                    &mut s_fa,
                    &mut s_lit,
                    w,
                    h,
                    px,
                    root_y + len,
                    arm_hi,
                    120,
                    80,
                );
            }
        }

        // 2. Long tentacles from the margin
        if k_spec.long > 0 {
            for k in 0..k_spec.long {
                let u = k as f64 / (k_spec.long - 1) as f64;
                let x0 = js_round(cx + (u - 0.5) * 2.0 * hw * 0.92);
                let y0 = bot_y(x0);
                let mut x = x0;
                let j_max = long_len as f64 * (0.75 + 0.25 * (k as f64 * 2.7).sin());
                let j_lim = j_max.ceil() as usize;
                for j in 0..j_lim {
                    if (j as f64) >= j_max {
                        break;
                    }
                    let jf = j as f64;
                    let want = f64::from(x0)
                        + (jf * 0.16 - ph + k as f64 * 1.7).sin() * (jf * 0.07)
                        + (u - 0.5) * jf * 0.08;
                    x = js_round(want).clamp(x - 1, x + 1);
                    let fa = (80.0 + jf * 3.2).min(230.0) as u8;
                    jelly_put(
                        &mut s.px,
                        &mut s_fa,
                        &mut s_lit,
                        w,
                        h,
                        f64::from(x),
                        y0 + jf,
                        tent,
                        fa,
                        70,
                    );
                }
            }
        }

        // 3. The bell, over the arms (arms show through as a tint)
        let in_bell = |x: i32, y: i32| -> bool {
            match top_y(x) {
                Some(ty) => y >= js_round(ty) && y <= js_round(bot_y(x)),
                None => false,
            }
        };
        for x in 0..w as i32 {
            let Some(ty) = top_y(x) else { continue };
            let by = bot_y(x);
            let dx = (f64::from(x) + 0.5 - cx) / hw;
            let ty_i = js_round(ty);
            let by_i = js_round(by);
            for y in ty_i..=by_i {
                let dy = (base - f64::from(y) - 0.5) / bh_s;
                let lowest = y == by_i;
                let edge = !in_bell(x, y - 1)
                    || ((!lowest || kind == JellyKind::Comb)
                        && (!in_bell(x - 1, y) || !in_bell(x + 1, y)))
                    || dx.abs() > 0.9
                    || (kind == JellyKind::Comb && lowest);
                let mut col = body;
                let mut fa = 105u8;
                let mut lit = 60u8;
                if edge {
                    col = rim;
                    fa = 60;
                    lit = 150;
                } else if dy > 0.5 && dx < -0.15 && dx > -0.6 {
                    col = mixc(body, 0xFFFF_FFFF, 0.45);
                    fa = 90;
                } else if y >= by_i - 1 && kind != JellyKind::Comb {
                    col = inner;
                    fa = 95;
                }

                match kind {
                    JellyKind::Moon => {
                        for k in 0..4 {
                            let gx = (k as f64 - 1.5) * 0.36;
                            let q = ((dx - gx) / 0.14).powi(2) + ((dy - 0.5) / 0.2).powi(2);
                            if q < 1.0 && q > 0.25 {
                                col = gon;
                                fa = 70;
                                lit = 190;
                            }
                        }
                    }
                    JellyKind::Barrel => {
                        if dy < 0.14 + 0.06 * (f64::from(x) * 1.7).sin() && !edge {
                            col = rim;
                            fa = 70;
                            lit = 120;
                        } else if dy > 0.2 && dy < 0.8 && (x + y).rem_euclid(3) == 0 {
                            col = inner;
                        }
                    }
                    JellyKind::Nettle => {
                        let a = dy.atan2(dx);
                        if (a * 8.0).sin().abs() < 0.28 && dy > 0.15 {
                            col = gon;
                            fa = 80;
                        }
                    }
                    JellyKind::Egg => {
                        let q = dx * dx / 0.2 + (dy - 0.35).powi(2) / 0.4;
                        if q < 1.0 {
                            col = if q < 0.4 {
                                mixc(gon, 0xFFFF_FFFF, 0.25)
                            } else {
                                gon
                            };
                            fa = 40;
                            lit = 110;
                        }
                    }
                    JellyKind::Blue => {
                        if (dy.atan2(dx) * 6.0).sin().abs() < 0.25 {
                            col = gon;
                        }
                    }
                    JellyKind::Lantern => {
                        if !edge && (dx * PI * 1.5).sin().abs() < 0.22 && dy > 0.05 {
                            col = rim;
                            fa = 75;
                            lit = 130;
                        } else if !edge && dy > 0.25 && dy < 0.6 && dx.abs() < 0.3 {
                            col = gon;
                            fa = 60;
                            lit = 200;
                        }
                    }
                    JellyKind::Cap => {
                        if !edge
                            && dy > 0.15
                            && (((dy * 7.0) as i32) % 2 == 0)
                            && (x + y).rem_euclid(2) == 0
                        {
                            col = gon;
                            fa = 85;
                            lit = 140;
                        }
                    }
                    JellyKind::Saucer => {
                        if !edge && ((dy + 0.2).atan2(dx) * 5.0).sin().abs() < 0.22 {
                            col = gon;
                            fa = 80;
                            lit = 120;
                        } else if !edge && dy > 0.55 {
                            col = mixc(body, 0xFFFF_FFFF, 0.3);
                        }
                    }
                    JellyKind::Lion => {
                        let rr = dx.hypot(dy * 1.1);
                        if !edge && rr > 0.42 && rr < 0.6 {
                            col = gon;
                            fa = 85;
                        } else if !edge && rr < 0.3 {
                            col = inner;
                            fa = 90;
                            lit = 80;
                        }
                    }
                    JellyKind::Comb => {
                        let ey = (base - f64::from(y) - 0.5) / bh_s;
                        for rx in [-0.62, -0.22, 0.22, 0.62] {
                            let rr = rx * (1.0 - ((ey - 0.27) / 0.75).powi(2)).max(0.0).sqrt();
                            if (dx - rr).abs() < 0.1
                                && ey > -0.3
                                && ey < 0.88
                                && (y + f).rem_euclid(3) != 0
                            {
                                let hh =
                                    (ey * 260.0 + (f as f64) * 60.0 + rx * 90.0).rem_euclid(360.0);
                                col = hsl(hh, 0.75, 0.74);
                                fa = 70;
                                lit = 200;
                            }
                        }
                        if !edge && col == body {
                            fa = 165;
                        }
                    }
                }
                jelly_over(
                    &mut s.px,
                    &mut s_fa,
                    &mut s_lit,
                    w,
                    h,
                    f64::from(x),
                    f64::from(y),
                    col,
                    fa,
                    lit,
                );
            }
        }

        // 4. Margin scallops and fine fringe tentacles
        let x_start = (cx - hw).ceil() as i32;
        let x_end = (cx + hw).floor() as i32;
        for x in x_start..=x_end {
            let by = js_round(bot_y(x));
            if kind == JellyKind::Barrel {
                if x % 2 == 0 {
                    jelly_put(
                        &mut s.px,
                        &mut s_fa,
                        &mut s_lit,
                        w,
                        h,
                        f64::from(x),
                        f64::from(by + 1),
                        rim,
                        70,
                        120,
                    );
                }
            } else if kind != JellyKind::Comb && (x & 1) == 0 {
                jelly_put(
                    &mut s.px,
                    &mut s_fa,
                    &mut s_lit,
                    w,
                    h,
                    f64::from(x),
                    f64::from(by + 1),
                    rim,
                    70,
                    160,
                );
            }
            if let Some([f_min, f_max]) = k_spec.fringe
                && x % 2 == 0
            {
                let span = (f_max - f_min + 1).max(1);
                let len = f_min + (x * 7).rem_euclid(span);
                for j in 0..len {
                    let x_off = if j > 1 {
                        js_round((f64::from(j) * 0.6 - ph + f64::from(x)).sin() * 0.6)
                    } else {
                        0
                    };
                    let fa = (110 + j * 26).min(230) as u8;
                    jelly_put(
                        &mut s.px,
                        &mut s_fa,
                        &mut s_lit,
                        w,
                        h,
                        f64::from(x + x_off),
                        f64::from(by + 2 + j),
                        tent,
                        fa,
                        90,
                    );
                }
            }
        }

        s.lit = Some(s_lit);
        s.fa = Some(s_fa);
        s.jelly = true;
        s.cy = Some(0);
        frames.push(s);
    }

    JellySpriteSet {
        frames,
        w,
        h,
        hue,
        bh,
        kind,
        grad: k_spec.grad,
    }
}

// ---------------------------------------------------------------------------
// 11 Special creature generators (`CREATURES`)
// ---------------------------------------------------------------------------

/// Sea turtle (`CREATURES.turtle` in `e3_fish.js`).
pub fn make_turtle(_rng: &mut Rng) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(4);
    let shell = hex("#5a6a32");
    let plate = hex("#8a8a48");
    let skin = hex("#8aa06a");
    let skin_d = hex("#5a7048");
    let belly = hex("#d8c890");
    const FL_SEQ: [f64; 4] = [0.0, 1.0, 2.0, 1.0];

    for &fl in &FL_SEQ {
        let w = 38usize;
        let h = 24usize;
        let mut s = Spr::new(w, h);
        let put = |px: &mut [u32], x: f64, y: f64, c: u32, l: f64| {
            let xi = js_round(x);
            let yi = js_round(y);
            if xi < 0 || yi < 0 || xi >= w as i32 || yi >= h as i32 {
                return;
            }
            px[(yi as usize) * w + (xi as usize)] = shade_c(c, l);
        };
        let draw_flip = |px: &mut [u32], x0: f64, y0: f64, len: f64, ang: f64, th: f64| {
            let k_lim = (len * 1.4).floor() as i32;
            for k in 0..=k_lim {
                let u = f64::from(k) / (len * 1.4);
                let px0 = x0 + ang.cos() * len * u;
                let py0 = y0 + ang.sin() * len * u;
                let tt = th * (1.0 - u * 0.7);
                let mut o = -tt;
                while o <= tt + 1e-9 {
                    put(
                        px,
                        px0 - ang.sin() * o,
                        py0 + ang.cos() * o,
                        skin,
                        if o > 0.0 { 0.36 } else { 0.6 },
                    );
                    o += 0.5;
                }
            }
        };
        draw_flip(&mut s.px, 22.0, 15.0, 12.0, 1.0 + fl * 0.35, 2.2);
        draw_flip(&mut s.px, 9.0, 15.0, 6.0, 2.2 - fl * 0.2, 1.5);
        for y in 0..h {
            for x in 0..w {
                let dx = (x as f64 + 0.5 - 16.0) / 12.0;
                let dy = (y as f64 + 0.5 - 13.0) / 8.0;
                if dy > 0.35 || dx * dx + dy * dy > 1.0 {
                    continue;
                }
                let v = (dy + 1.0) / 1.35;
                let mut c = shell;
                if ((x + (y >> 2) * 3) % 6) == 0 || (y % 4) == 0 {
                    c = mixc(shell, hex("#2a3018"), 0.5);
                } else if vn2(x as f64 * 0.5, y as f64 * 0.6, 3) > 0.6 {
                    c = plate;
                }
                if dy > 0.2 {
                    c = belly;
                }
                put(
                    &mut s.px,
                    x as f64,
                    y as f64,
                    c,
                    quant_l(0.86 - 0.55 * v, x, y, true),
                );
            }
        }
        for y in 0..h {
            for x in 0..w {
                let dx = (x as f64 + 0.5 - 31.0) / 4.2;
                let dy = (y as f64 + 0.5 - 12.5) / 3.0;
                if dx * dx + dy * dy <= 1.0 {
                    put(
                        &mut s.px,
                        x as f64,
                        y as f64,
                        skin,
                        quant_l(0.78 - dy * 0.3, x, y, false),
                    );
                }
            }
        }
        for x in 26..29 {
            for y in 11..15 {
                put(&mut s.px, x as f64, y as f64, skin_d, 0.55);
            }
        }
        s.px[11 * w + 33] = hex("#0e0a16");
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let w = frames[0].w;
    let h = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w,
        h,
    }
}

/// Manta ray (`CREATURES.manta` in `e3_fish.js`).
pub fn make_manta(_rng: &mut Rng) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(6);
    const NF: usize = 6;
    let back = hex("#26344a");
    let edge = hex("#3d5270");
    let patch = hex("#dfe7ee");
    let belly = hex("#c8d3dc");

    for f in 0..NF {
        let w = 60usize;
        let h = 50usize;
        let cx = 31.0;
        let cy = 25.0;
        let ph = (f as f64) / (NF as f64) * PI * 2.0;
        let beat = ph.cos();
        let span = 0.86 + 0.14 * beat;
        let curl = (1.0 - beat) * 2.0;

        let make_wing = |sgn: f64, sc: f64| -> Vec<[f64; 2]> {
            let k = span * sc;
            let mut p = Vec::new();
            bez(
                &mut p,
                [cx + 9.0, cy + sgn * 1.5],
                [cx + 8.0 - curl * 0.5, cy + sgn * 21.0 * k],
                [cx - 9.0 + curl, cy + sgn * 24.0 * k],
                14,
            );
            bez(
                &mut p,
                [cx - 9.0 + curl, cy + sgn * 24.0 * k],
                [cx - 3.0, cy + sgn * 10.0 * k],
                [cx - 11.0, cy + sgn * 2.5],
                12,
            );
            p
        };
        let far = make_wing(-1.0, 0.86);
        let near = make_wing(1.0, 1.0);
        let tw = ph.sin() * 1.2;

        let m = ss_mask(w, h, |x, y| {
            let ex = (x - cx) / 12.5;
            let ey = (y - cy) / 5.6;
            if ex * ex + ey * ey <= 1.0 {
                return 1;
            }
            if x > cx + 8.0
                && x < cx + 13.5
                && (y - cy).abs() < 4.6 - (x - cx - 12.0).max(0.0) * 0.8
            {
                return 1;
            }
            for sg in [-1.0, 1.0] {
                if seg_d(x, y, cx + 12.0, cy + sg * 3.2, cx + 16.5, cy + sg * 4.2) < 0.95
                    || seg_d(x, y, cx + 16.5, cy + sg * 4.2, cx + 17.5, cy + sg * 2.6) < 0.7
                {
                    return 4;
                }
            }
            if x < cx - 9.0
                && x > cx - 30.0
                && (y - (cy + ((cx - x) * 0.25 + ph).sin() * tw * 0.4 + (cx - x) * 0.03)).abs()
                    < if x > cx - 14.0 { 0.9 } else { 0.55 }
            {
                return 1;
            }
            if in_poly(x, y, &near) {
                return 2;
            }
            if in_poly(x, y, &far) {
                return 3;
            }
            0
        });

        let mut s = Spr::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let id = m[y * w + x];
                if id == 0 {
                    continue;
                }
                let mut c = back;
                let mut l;
                let dy = y as f64 + 0.5 - cy;
                let dx = x as f64 + 0.5 - cx;
                if id == 1 {
                    l = 0.6 - dy.abs() * 0.03 + if dx > 6.0 { 0.04 } else { 0.0 };
                } else if id == 4 {
                    c = edge;
                    l = 0.6;
                } else {
                    let near1 = id == 2;
                    let r = dy.abs() / (22.0 * span);
                    let lead = dx + dy.abs() * 0.15;
                    l = (if near1 { 0.56 } else { 0.51 }) + clamp(lead * 0.015, -0.08, 0.05)
                        - r * 0.06
                        + 0.02 * beat;
                    if beat < -0.2 && r > 0.72 {
                        c = mixc(back, belly, 0.1 + 0.1 * ((r - 0.72) / 0.25).min(1.0));
                        l = 0.5;
                    }
                    if dx > -2.0
                        && dx < 5.0
                        && dy.abs() > 4.5
                        && dy.abs() < 8.5 + dx * 0.3
                        && (dx - dy.abs() * 0.45) > -3.5
                    {
                        c = mixc(patch, edge, 0.25);
                        l = if near1 { 0.6 } else { 0.5 };
                    }
                }
                s.px[y * w + x] = shade_c(c, quant_l(l, x, y, false));
            }
        }
        s.px[(25 - 3) * w + 31 + 11] = hex("#0e0a16");
        s.px[(25 + 3) * w + 31 + 11] = hex("#0e0a16");
        keep_connected(&mut s, 31, 25);
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let w = frames[0].w;
    let h = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w,
        h,
    }
}

/// Seahorse (`CREATURES.seahorse` in `e3_fish.js`).
pub fn make_seahorse(_rng: &mut Rng, hue: f64) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(2);
    let body = hsl(hue, 0.6, 0.55);
    let fin = hsl(hue + 20.0, 0.5, 0.8);
    for f in 0..2 {
        let w = 13usize;
        let h = 24usize;
        let mut m = vec![0u8; w * h];
        mask_disc(&mut m, w, h, 7.0, 4.5, 2.8, 2.6, 1);
        mask_line(&mut m, w, h, 8.0, 4.0, 12.0, 5.0, 1.6, 1);
        mask_disc(&mut m, w, h, 6.5, 1.8, 1.0, 1.2, 1);
        for y in 7..17 {
            let x = 5.6 + ((y - 7) as f64 * 0.33).sin() * 1.6;
            mask_disc(
                &mut m,
                w,
                h,
                x,
                y as f64,
                3.0 - (y - 7) as f64 * 0.17,
                1.0,
                1,
            );
        }
        let mut a = 0.0_f64;
        while a < 4.6 {
            let rr = 2.4 - a * 0.42;
            if rr < 0.4 {
                break;
            }
            mask_disc(
                &mut m,
                w,
                h,
                5.0 + a.cos() * rr,
                19.0 + a.sin() * rr * 0.9,
                0.8,
                0.8,
                1,
            );
            a += 0.22;
        }
        mask_line(&mut m, w, h, 5.0, 16.0, 5.0, 19.0, 1.2, 1);
        for y in 9..14 {
            let x = 2 + if f != 0 && y % 2 != 0 { 1 } else { 0 };
            m[y * w + x] = 2;
        }
        let mut s = Spr::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let k = m[y * w + x];
                if k == 0 {
                    continue;
                }
                let lv = if k == 1 && (y % 2 == 0) && y > 6 && y < 18 {
                    0.34
                } else {
                    0.6 + if x > 6 { -0.12 } else { 0.1 }
                };
                s.px[y * w + x] =
                    shade_c(if k == 1 { body } else { fin }, quant_l(lv, x, y, false));
            }
        }
        s.px[4 * w + 8] = hex("#0e0a16");
        s.px[3 * w + 8] = hex("#ffffff");
        keep_connected(&mut s, 6, 10);
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let w = frames[0].w;
    let h = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w,
        h,
    }
}

/// Crab (`CREATURES.crab` in `e3_fish.js`).
pub fn make_crab(_rng: &mut Rng, hue: f64) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(2);
    let r0 = ramp(hue, 0.65, 0.5, 5, 0.4);
    let r1 = ramp(hue - 8.0, 0.7, 0.45, 4, 0.35);
    let r2 = ramp(hue, 0.4, 0.35, 3, 0.2);

    for f in 0..2 {
        let w = 15usize;
        let h = 10usize;
        let mut m = vec![0u8; w * h];
        mask_disc(&mut m, w, h, 7.5, 6.0, 4.5, 2.8, 1);
        for k in 0..3 {
            let lx = 4.0 + k as f64 * 1.5;
            let o = ((f + k) % 2) as f64;
            mask_line(&mut m, w, h, lx, 7.0, lx - 2.0, 9.0 - o, 1.0, 3);
            mask_line(&mut m, w, h, 15.0 - lx, 7.0, 17.0 - lx, 9.0 - o, 1.0, 3);
        }
        mask_disc(&mut m, w, h, 2.0, 3.0 - f as f64 * 0.5, 1.8, 1.6, 2);
        mask_disc(&mut m, w, h, 13.0, 3.0 - (1 - f) as f64 * 0.5, 1.8, 1.6, 2);
        mask_line(&mut m, w, h, 3.0, 5.0, 4.5, 6.0, 1.0, 1);
        mask_line(&mut m, w, h, 12.0, 5.0, 10.5, 6.0, 1.0, 1);
        let mut s = shade_mask(&m, w, h, &[&r0, &r1, &r2], ShadeOpts::default());
        s.px[3 * w + 6] = hex("#120c1c");
        s.px[3 * w + 8] = hex("#120c1c");
        s.px[2 * w + 6] = hex("#ffffff");
        s.px[2 * w + 8] = hex("#ffffff");
        frames.push(outline_spr(&s, hex("#200e10")));
    }
    let w = frames[0].w;
    let h = frames[0].h;
    let left = frames.clone();
    CreatureSpriteSet {
        right: frames,
        left,
        w,
        h,
    }
}

/// Octopus (`CREATURES.octopus` in `e3_fish.js`).
pub fn make_octopus(_rng: &mut Rng, hue: f64) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(4);
    let skin = hsl(hue, 0.6, 0.52);
    let suck = hsl(hue + 15.0, 0.4, 0.78);
    for f in 0..4 {
        let w = 26usize;
        let h = 24usize;
        let mut m = vec![0u8; w * h];
        for k in 0..6 {
            let mut x = 8.5 + k as f64 * 1.8;
            let mut y = 11.0;
            let mut a = PI / 2.0 + (k as f64 - 2.5) * 0.42;
            for i in 0..11 {
                a += (f as f64 * 1.57 + k as f64 + i as f64 * 0.55).sin() * 0.22;
                x += a.cos() * 0.8;
                y += a.sin() * 0.8;
                let r = (1.4 - i as f64 * 0.07).max(0.7);
                mask_disc(
                    &mut m,
                    w,
                    h,
                    x,
                    y,
                    r,
                    r,
                    if i > 2 && i % 2 != 0 { 2 } else { 1 },
                );
            }
        }
        mask_disc(&mut m, w, h, 13.0, 6.5, 6.0, 6.5, 1);
        let mut s = Spr::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let k = m[y * w + x];
                if k == 0 {
                    continue;
                }
                let lv = 0.85 - (y as f64 / h as f64) * 0.55 - (x as f64 / w as f64 - 0.5) * 0.15;
                s.px[y * w + x] =
                    shade_c(if k == 1 { skin } else { suck }, quant_l(lv, x, y, true));
            }
        }
        for ex in [10usize, 16] {
            s.px[8 * w + ex] = hex("#ffe36a");
            s.px[8 * w + ex + 1] = hex("#0e0a16");
        }
        keep_connected(&mut s, 13, 6);
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let w = frames[0].w;
    let h = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w,
        h,
    }
}

/// Humpback whale (`CREATURES.whale` in `e3_fish.js`).
pub fn make_whale(_rng: &mut Rng) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(4);
    let back = hex("#2a394d");
    let side = hex("#3b4e66");
    let bel = hex("#d3dce3");
    let knob = hex("#55677f");
    let fin = hex("#e3e9ee");
    let w = 128usize;
    let h = 60usize;
    let x0 = 34.0;
    let x1 = 124.0;
    let len = x1 - x0;
    let cy0 = 26.0;
    const FANG_OFF: [f64; 4] = [0.0, 0.08, 0.14, 0.08];

    for (f, &fang_off) in FANG_OFF.iter().enumerate() {
        let sw = (f as f64 * PI / 2.0).sin();
        let mid = |t: f64| cy0 + (1.0 - t).powf(2.2) * sw * 5.0;
        let half = |t: f64| {
            if t < 0.6 {
                2.6 + 9.4 * (t / 0.6 * PI / 2.0).sin()
            } else {
                12.0 - 8.0 * ((t - 0.6) / 0.4).powf(1.6)
            }
        };
        let top_y = |t: f64| {
            mid(t)
                - half(t) * 0.82
                - if (t - 0.36).abs() < 0.05 {
                    (0.05 - (t - 0.36).abs()) * 50.0 * if t < 0.36 { 1.0 } else { 1.6 } * 0.6
                } else {
                    0.0
                }
                + if t > 0.78 { (t - 0.78) * 6.0 } else { 0.0 }
        };
        let bot_y = |t: f64| mid(t) + half(t) * if t > 0.5 { 1.12 } else { 1.0 };

        let fy = mid(0.0);
        let fa = sw * 0.35;
        let rot = |px: f64, py: f64| -> [f64; 2] {
            [
                x0 + (px - x0) * fa.cos() - (py - fy) * fa.sin() * 0.2,
                fy + (py - fy) * (0.78 + 0.22 * (fa * 2.0).cos()) + (px - x0) * fa.sin() * 0.9,
            ]
        };
        let make_lobe = |sg: f64| -> Vec<[f64; 2]> {
            let mut p = Vec::new();
            let k = if sg < 0.0 { 0.7 } else { 1.0 };
            bez(
                &mut p,
                [x0 + 3.0, fy + sg * 1.8],
                [x0 - 9.0, fy + sg * 4.0 * k],
                [x0 - 25.0, fy + sg * 10.0 * k],
                14,
            );
            bez(
                &mut p,
                [x0 - 25.0, fy + sg * 10.0 * k],
                [x0 - 15.0, fy + sg * 5.0 * k],
                [x0 - 15.0, fy + sg * 0.8],
                12,
            );
            p.push([x0 - 13.0, fy - sg * 0.7]);
            p.push([x0 + 4.0, fy - sg * 0.7]);
            p.into_iter().map(|[a, b]| rot(a, b)).collect()
        };
        let up = make_lobe(-1.0);
        let dn = make_lobe(1.0);

        let fr0 = [x0 + len * 0.68, cy0 + 9.0];
        let fang = 0.7 + fang_off;
        let flen = 34.0;
        let ftip = [fr0[0] - fang.cos() * flen, fr0[1] + fang.sin() * flen * 0.5];

        let m = ss_mask(w, h, |x, y| {
            if x >= x0 && x <= x1 {
                let t = (x - x0) / len;
                let ty = top_y(t);
                let by = bot_y(t);
                if y >= ty && y <= by {
                    if t > 0.985 {
                        let r = (t - 0.985) / 0.015;
                        let cyy = (ty + by) / 2.0;
                        if (y - cyy).abs() > (by - ty) / 2.0 * (1.0 - r * r).max(0.0).sqrt() {
                            return 0;
                        }
                    }
                    return 1;
                }
            }
            let d = seg_d(x, y, fr0[0], fr0[1], ftip[0], ftip[1]);
            let u = clamp((fr0[0] - x) / (fr0[0] - ftip[0]), 0.0, 1.0);
            if d < 4.0 * (1.0 - u * 0.65) + 0.4 && u > 0.12 {
                return 3;
            }
            if in_poly(x, y, &up) {
                return 4;
            }
            if in_poly(x, y, &dn) {
                return 5;
            }
            0
        });

        let mut s = Spr::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let id = m[y * w + x];
                if id == 0 {
                    continue;
                }
                let mut c;
                let mut l;
                if id == 1 {
                    let t = clamp((x as f64 + 0.5 - x0) / len, 0.0, 1.0);
                    let ty = top_y(t);
                    let by = bot_y(t);
                    let v = (y as f64 + 0.5 - ty) / (by - ty).max(1.0);
                    let belly = 0.86 - 0.24 * sstep(0.5, 0.68, t) - (t - 0.68).max(0.0) * 0.3;
                    c = if v < 0.32 {
                        back
                    } else if v < belly {
                        side
                    } else {
                        bel
                    };
                    l = if c == bel { 0.68 } else { 0.56 - v * 0.12 };
                    let gb = js_round(by) - y as i32;
                    let gk = gb.div_euclid(3);
                    if c == bel
                        && gb > 1
                        && gb.rem_euclid(3) == 2
                        && t > 0.6 + 0.08 * hash2(gk, 1, 5)
                        && t < 0.985
                    {
                        c = mixc(bel, side, 0.5);
                        l = 0.5;
                    }
                    if c == bel
                        && hash2((x >> 1) as i32, (y >> 1) as i32, 3)
                            < 0.35
                                * (1.0 - sstep(0.55, 0.72, t))
                                * if v < belly + 0.1 { 1.0 } else { 0.0 }
                    {
                        c = mixc(bel, side, 0.5);
                        l = 0.55;
                    }
                    if t > 0.8 && v < 0.3 && hash2(x as i32, y as i32, 9) < 0.22 {
                        c = knob;
                        l = 0.74;
                    }
                    if v < 0.08 {
                        l += 0.12;
                    }
                } else if id == 3 {
                    let d =
                        (y as f64 + 0.5) - (fr0[1] + (fr0[0] - x as f64 - 0.5) * fang.tan() * 0.5);
                    c = if d < -0.6 { side } else { fin };
                    l = if d < -0.6 {
                        0.55
                    } else {
                        0.72 - if d > 1.4 { 0.12 } else { 0.0 }
                    };
                    if d > 1.6 && (x % 4) == 0 {
                        c = mixc(fin, side, 0.3);
                        l = 0.55;
                    }
                } else {
                    let dd = (y as f64 + 0.5 - fy).abs() / 10.0;
                    c = if id == 4 { back } else { side };
                    l = 0.6 - dd * 0.12 + if id == 4 { 0.06 } else { -0.04 };
                    if dd > 0.55 && ((x + y) % 3) == 0 {
                        l -= 0.15;
                    }
                }
                s.px[y * w + x] = shade_c(c, quant_l(l, x, y, false));
            }
        }

        let ex = x0 as i32 + js_round(len * 0.86);
        let et = (f64::from(ex) - x0) / len;
        let ey = js_round(top_y(et) + (bot_y(et) - top_y(et)) * 0.5);
        if ex >= 0 && (ex as usize) < w && ey >= 0 && (ey as usize) < h {
            let idx = (ey as usize) * w + (ex as usize);
            if s.px[idx] != 0 {
                s.px[idx] = hex("#0e0a16");
            }
        }
        for x in (ex - 3)..(x1 as i32 - 1) {
            if x < 0 || (x as usize) >= w {
                continue;
            }
            let t = (f64::from(x) - x0) / len;
            let yy = js_round(top_y(t) + (bot_y(t) - top_y(t)) * (0.6 - f64::from(x - ex) * 0.012));
            if yy >= 0 && (yy as usize) < h {
                let idx = (yy as usize) * w + (x as usize);
                if s.px[idx] != 0 {
                    s.px[idx] = shade_c(side, 0.3);
                }
            }
        }
        keep_connected(&mut s, x0 as usize + 40, cy0 as usize);
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let rw = frames[0].w;
    let rh = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w: rw,
        h: rh,
    }
}

/// Sea snail (`CREATURES.snail` in `e3_fish.js`).
pub fn make_snail(_rng: &mut Rng) -> CreatureSpriteSet {
    let w = 12usize;
    let h = 9usize;
    let mut s = Spr::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f64 + 0.5 - 5.0) / 3.8;
            let dy = (y as f64 + 0.5 - 4.2) / 3.6;
            let q = dx * dx + dy * dy;
            if q <= 1.0 {
                let a = dy.atan2(dx);
                let rr = q.sqrt();
                let st = (a / TAU + rr * 1.6).rem_euclid(0.5) < 0.12;
                let col = if st { hex("#6a3a1e") } else { hex("#c8743a") };
                s.px[y * w + x] = shade_c(col, quant_l(0.82 - (dy + 1.0) * 0.28, x, y, false));
            }
        }
    }
    for x in 1..12 {
        s.px[8 * w + x] = shade_c(hex("#b8b070"), 0.55);
    }
    s.px[7 * w + 10] = shade_c(hex("#b8b070"), 0.6);
    s.px[6 * w + 11] = shade_c(hex("#b8b070"), 0.6);
    s.px[5 * w + 11] = hex("#0e0a16");
    let o = selout(&s);
    let rw = o.w;
    let rh = o.h;
    let left = vec![flip_spr(&o)];
    CreatureSpriteSet {
        right: vec![o],
        left,
        w: rw,
        h: rh,
    }
}

/// Squid (`CREATURES.squid` in `e3_fish.js`).
pub fn make_squid(_rng: &mut Rng, hue: f64) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(6);
    const NF: usize = 6;
    let base = hsl(hue, 0.55, 0.62);
    let dot = hsl(hue - 8.0, 0.7, 0.42);
    let fin = hsl(hue + 10.0, 0.45, 0.74);
    let eye_c = hex("#14101e");
    let w = 42usize;
    let h = 20usize;

    for f in 0..NF {
        let cy = 10.0;
        let ph = (f as f64) / (NF as f64) * PI * 2.0;
        let c = (1.0 + ph.cos()) / 2.0;
        let mx0 = 15.0;
        let mx1 = 40.0;
        let mt = 3.6 * (0.8 + 0.2 * c);
        let flap = ph.sin();
        let hx = 12.0;
        let mut arms: Vec<(f64, f64, f64, bool)> = Vec::with_capacity(10);
        for k in 0..8 {
            let u = k as f64 / 7.0 - 0.5;
            let alen = 9.5 - u.abs() * 2.5 + (1.0 - c) * 1.5;
            arms.push((
                hx - alen,
                cy + u * (1.2 + 6.0 * c) + (ph + k as f64).sin() * 0.5,
                0.85,
                false,
            ));
        }
        for sg in [-1.0, 1.0] {
            arms.push((
                hx - 14.0 - (1.0 - c) * 1.5,
                cy + sg * (0.6 + 2.4 * c) + (ph * 2.0 + sg).sin() * 0.6,
                0.6,
                true,
            ));
        }
        let m = ss_mask(w, h, |x, y| {
            let dy = y - cy;
            if x >= mx0 && x <= mx1 {
                let u = (x - mx0) / (mx1 - mx0);
                let ht = if u < 0.15 {
                    mt * (0.86 + u)
                } else {
                    mt * 1.01 * (1.0 - ((u - 0.15) / 0.85).powf(1.7)).max(0.0).powf(0.85)
                } + 0.3;
                if dy.abs() < ht {
                    return 1;
                }
                if u > 0.55 {
                    let fu = (u - 0.55) / 0.45;
                    let fh = (3.6 + flap * 1.1 * if dy < 0.0 { 1.0 } else { -1.0 })
                        * (1.0 - (2.0 * fu - 1.1).abs());
                    if fh > 0.0 && dy.abs() < ht + fh {
                        return 2;
                    }
                }
            }
            if x >= hx && x < mx0 + 0.5 && dy.abs() < 2.4 + (x - hx) * 0.25 {
                return 1;
            }
            if x < hx + 1.0 {
                for &(ex, ey, th, club) in &arms {
                    let d = seg_d(x, y, hx + 0.5, cy + (ey - cy) * 0.25, ex, ey);
                    let tt = clamp((hx - x) / (hx - ex), 0.0, 1.0);
                    if d < th * (1.0 - tt * 0.45) {
                        return 3;
                    }
                    if club && (x - ex).hypot(y - ey) < 1.2 {
                        return 3;
                    }
                }
            }
            0
        });

        let mut s = paint_mask(w, h, &m, |id, x, y| {
            let dy = (y as f64 + 0.5 - cy) / 4.0;
            let mut col = if id == 2 { fin } else { base };
            let mut l = 0.64 - dy * 0.18;
            if id == 1 && hash2(x as i32, y as i32, 31 + f as u32) < 0.14 {
                col = dot;
            }
            if id == 3 {
                l -= 0.08;
            }
            Some((shade_c(col, quant_l(l, x, y, true)), 0))
        });
        let cyu = cy as usize;
        for (ex, ey) in [(13, cyu - 1), (14, cyu - 1), (13, cyu), (14, cyu)] {
            s.px[ey * w + ex] = eye_c;
        }
        s.px[(cyu - 1) * w + 14] = hex("#e8f4ff");
        keep_connected(&mut s, 22, cyu);
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let rw = frames[0].w;
    let rh = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w: rw,
        h: rh,
    }
}

/// Cuttlefish (`CREATURES.cuttle` in `e3_fish.js`).
pub fn make_cuttle(_rng: &mut Rng, hue: f64) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(6);
    const NF: usize = 6;
    let base = hsl(hue, 0.32, 0.56);
    let dark = hsl(hue - 10.0, 0.45, 0.32);
    let pale = hsl(hue + 20.0, 0.25, 0.8);
    let skirt = hsl(hue + 30.0, 0.35, 0.74);

    for f in 0..NF {
        let w = 34usize;
        let h = 18usize;
        let cx = 14.0;
        let cy = 9.0;
        let ph = (f as f64) / (NF as f64) * PI * 2.0;

        let m = ss_mask(w, h, |x, y| {
            let ex = (x - cx) / 10.5;
            let ey = (y - cy) / 4.6;
            let e = ex * ex + ey * ey;
            if e <= 1.0 {
                return 1;
            }
            if x > cx - 10.0 && x < cx + 10.0 {
                let sk = 1.6 + 0.8 * ((x - cx) * 0.75 - ph * if y < cy { 1.0 } else { -1.0 }).sin();
                if ey.abs() > 0.0 && e <= (1.0 + sk / 4.6).powi(2) && (x - cx).abs() < 10.5 {
                    return 2;
                }
            }
            if x >= cx + 9.0 && x <= cx + 13.5 && (y - cy).abs() < 2.8 {
                return 1;
            }
            if x > cx + 13.0 {
                for k in 0..5 {
                    let kf = k as f64 - 2.0;
                    let a = kf * (0.16 + 0.04 * ph.sin());
                    let alen = 6.0 - kf.abs() * 0.8;
                    if seg_d(
                        x,
                        y,
                        cx + 13.0,
                        cy + kf * 0.6,
                        cx + 13.0 + a.cos() * alen,
                        cy + kf * 0.6 + a.sin() * alen + (ph + k as f64).sin() * 0.4,
                    ) < 0.75
                    {
                        return 3;
                    }
                }
            }
            0
        });

        let mut s = paint_mask(w, h, &m, |id, x, y| {
            let dy = (y as f64 + 0.5 - cy) / 5.0;
            if id == 2 {
                return Some((shade_c(skirt, quant_l(0.62 - dy * 0.1, x, y, false)), 0));
            }
            let mut col = base;
            let l = 0.6 - dy * 0.22;
            let band = ((x as f64 - cx) * 0.9 + ph * 2.0 + (y as f64 - cy) * 0.25).sin();
            if id == 1 && dy < 0.5 && band > 0.55 {
                col = dark;
            } else if id == 1 && dy > 0.55 {
                col = pale;
            }
            if id == 1 && dy < 0.0 && hash2(x as i32, y as i32, 77) < 0.08 {
                col = pale;
            }
            Some((shade_c(col, quant_l(l, x, y, true)), 0))
        });

        let ex = cx as usize + 10;
        let ey = cy as usize - 2;
        s.px[ey * w + ex] = hex("#f2e6b0");
        s.px[ey * w + ex + 1] = hex("#f2e6b0");
        s.px[(ey + 1) * w + ex] = hex("#1a1424");
        s.px[(ey + 1) * w + ex + 1] = hex("#f2e6b0");
        keep_connected(&mut s, cx as usize, cy as usize);
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let rw = frames[0].w;
    let rh = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w: rw,
        h: rh,
    }
}

/// Nautilus (`CREATURES.nautilus` in `e3_fish.js`).
pub fn make_nautilus(_rng: &mut Rng) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(4);
    const NF: usize = 4;
    let cream = hex("#efe2c4");
    let stripe = hex("#a2522c");
    let hood = hex("#6a3a2a");
    let tent = hex("#e4c6a8");
    let pearl = hex("#d8d0e8");

    for f in 0..NF {
        let w = 24usize;
        let h = 20usize;
        let cx = 14.0;
        let cy = 10.0;
        let rad = 8.2;
        let ph = (f as f64) / (NF as f64) * PI * 2.0;

        let m = ss_mask(w, h, |x, y| {
            let d = (x - cx).hypot(y - cy);
            if d <= rad {
                return 1;
            }
            if x < cx - 3.0
                && x > cx - 8.5
                && y > cy - 4.5
                && y < cy + 4.0
                && y < cy - 0.5
                && x > cx - 7.8
            {
                return 2;
            }
            if x < cx - 3.0 {
                for k in 0..6 {
                    let yy = cy - 0.5 + k as f64 * 0.9;
                    let tlen = 5.0 + (k % 2) as f64 * 1.5;
                    if seg_d(
                        x,
                        y,
                        cx - 5.0,
                        yy,
                        cx - 5.0 - tlen,
                        yy + (ph + k as f64 * 0.9).sin() * 1.2 + (k as f64 - 2.5) * 0.5,
                    ) < 0.55
                    {
                        return 3;
                    }
                }
            }
            0
        });

        let mut s = paint_mask(w, h, &m, |id, x, y| {
            let dx = x as f64 + 0.5 - cx;
            let dy = y as f64 + 0.5 - cy;
            let d = dx.hypot(dy);
            let a = dy.atan2(dx);
            if id == 2 {
                return Some((shade_c(hood, quant_l(0.6 - dy * 0.05, x, y, false)), 0));
            }
            if id == 3 {
                return Some((shade_c(tent, quant_l(0.58, x, y, false)), 0));
            }
            let sp = (a + PI) / (PI * 2.0);
            let coil = d.max(0.6).ln() / rad.ln() - sp * 0.28;
            let mut col = cream;
            if d < 2.0 {
                col = pearl;
            } else if ((coil * 3.2) % 1.0) < 0.12 {
                col = mixc(cream, stripe, 0.5);
            } else if d > rad * 0.45
                && dy < rad * 0.55
                && (a * 9.0 + d * 0.5).sin() > 0.35
                && !(dx < -2.0 && dy.abs() < 4.0)
            {
                col = stripe;
            }
            let lv = 0.66 - dy * 0.03 - if d > rad - 1.0 && dy > 0.0 { 0.12 } else { 0.0 };
            Some((shade_c(col, quant_l(lv, x, y, true)), 0))
        });

        s.px[(cy as usize - 2) * w + cx as usize - 5] = hex("#14101e");
        keep_connected(&mut s, cx as usize, cy as usize);
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let rw = frames[0].w;
    let rh = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w: rw,
        h: rh,
    }
}

/// Ocean sunfish / Mola mola (`CREATURES.mola` in `e3_fish.js`).
pub fn make_mola(_rng: &mut Rng) -> CreatureSpriteSet {
    let mut frames = Vec::with_capacity(6);
    const NF: usize = 6;
    let body = hex("#9aa8b4");
    let dark = hex("#5a6a78");
    let pale = hex("#dce4ea");
    let spot = hex("#c4ced6");

    for f in 0..NF {
        let w = 44usize;
        let h = 56usize;
        let cx = 22.0;
        let cy = 28.0;
        let ph = (f as f64) / (NF as f64) * PI * 2.0;
        let sw = ph.sin() * 3.2;
        let make_fin = |sg: f64| -> [[f64; 2]; 5] {
            [
                [cx - 3.0, cy + sg * 10.0],
                [cx - 4.0 + sw * 0.5, cy + sg * 20.0],
                [cx - 7.0 + sw, cy + sg * 25.0],
                [cx - 10.0 + sw, cy + sg * 24.0],
                [cx - 14.0, cy + sg * 10.0],
            ]
        };
        let up = make_fin(-1.0);
        let dn = make_fin(1.0);

        let m = ss_mask(w, h, |x, y| {
            let ex = (x - cx) / 15.0;
            let ey = (y - cy) / 14.0;
            if ex * ex + ey * ey <= 1.0 {
                return 1;
            }
            if x < cx - 11.0
                && x > cx - 19.0
                && (y - cy).abs() < 11.0 - (cx - 11.0 - x) * 0.4
                && (x - (cx - 19.0)) > 1.6 * ((y - cy) * 0.55).sin().abs()
            {
                return 2;
            }
            if in_poly(x, y, &up) || in_poly(x, y, &dn) {
                return 3;
            }
            0
        });

        let mut s = paint_mask(w, h, &m, |id, x, y| {
            let dy = (y as f64 + 0.5 - cy) / 14.0;
            let dx = (x as f64 + 0.5 - cx) / 15.0;
            if id == 3 || id == 2 {
                return Some((shade_c(dark, quant_l(0.58 - dy * 0.08, x, y, false)), 0));
            }
            let mut col = if dy > 0.35 { pale } else { body };
            if vn2(x as f64 * 0.35, y as f64 * 0.35, 9) > 0.68 {
                col = spot;
            }
            Some((
                shade_c(col, quant_l(0.66 - dy * 0.16 + dx * 0.04, x, y, true)),
                0,
            ))
        });

        let ex = cx as usize + 8;
        let ey = cy as usize - 3;
        for (a, b) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            s.px[(ey + b) * w + ex + a] = hex("#1c1a26");
        }
        s.px[ey * w + ex] = hex("#f0f4f8");
        let cyu = cy as usize;
        let cxu = cx as usize;
        s.px[(cyu + 1) * w + cxu + 14] = hex("#3a3440");
        s.px[(cyu + 2) * w + cxu + 14] = hex("#3a3440");
        for k in 0..4 {
            s.px[(cyu - 1 + k) * w + cxu + 6 - (k >> 1)] = shade_c(dark, 0.6);
        }
        keep_connected(&mut s, cxu, cyu);
        frames.push(selout(&s));
    }
    let left = flip_all(&frames);
    let rw = frames[0].w;
    let rh = frames[0].h;
    CreatureSpriteSet {
        right: frames,
        left,
        w: rw,
        h: rh,
    }
}

/// Unified dispatcher for all 11 non-jellyfish `CREATURES` generators.
pub fn make_creature(kind: CreatureKind, rng: &mut Rng, hue: f64) -> CreatureSpriteSet {
    match kind {
        CreatureKind::Turtle => make_turtle(rng),
        CreatureKind::Manta => make_manta(rng),
        CreatureKind::Seahorse => make_seahorse(rng, hue),
        CreatureKind::Crab => make_crab(rng, hue),
        CreatureKind::Octopus => make_octopus(rng, hue),
        CreatureKind::Whale => make_whale(rng),
        CreatureKind::Snail => make_snail(rng),
        CreatureKind::Squid => make_squid(rng, hue),
        CreatureKind::Cuttle => make_cuttle(rng, hue),
        CreatureKind::Nautilus => make_nautilus(rng),
        CreatureKind::Mola => make_mola(rng),
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn non_empty_pixels(s: &Spr) -> usize {
        s.px.iter().filter(|&&p| p != 0).count()
    }

    #[test]
    fn all_28_named_species_generate_deterministically() {
        assert_eq!(SpeciesId::ALL.len(), 28);
        for id in SpeciesId::ALL {
            let sp = species_spec(id);
            assert_eq!(sp.id, id.as_str());
            assert_eq!(SpeciesId::from_str(id.as_str()), Some(id));
            assert!(!sp.generated);

            let mut rng_a = Rng::new(1000 + id.index() as u32);
            let mut rng_b = Rng::new(1000 + id.index() as u32);
            let a = make_fish(&sp, &mut rng_a, 1.0);
            let b = make_fish(&sp, &mut rng_b, 1.0);

            assert_eq!(a.right.len(), 4, "species {}", sp.id);
            assert_eq!(a.left.len(), 4, "species {}", sp.id);
            assert!(
                a.w >= 10 && a.h >= 6,
                "species {} dims {}x{}",
                sp.id,
                a.w,
                a.h
            );
            assert_eq!(
                (a.w, a.h, a.len, a.ht, a.lum),
                (b.w, b.h, b.len, b.ht, b.lum)
            );

            for fr in 0..4 {
                assert!(
                    non_empty_pixels(&a.right[fr]) > 10,
                    "species {} frame {}",
                    sp.id,
                    fr
                );
                assert_eq!(
                    a.right[fr].px, b.right[fr].px,
                    "species {} determinism",
                    sp.id
                );
                assert_eq!(
                    a.left[fr].px, b.left[fr].px,
                    "species {} flip determinism",
                    sp.id
                );
                assert!(a.right[fr].lit.is_some());
                assert!(a.right[fr].fa.is_some());
                assert!(a.right[fr].cy.is_some());
                assert_eq!(a.left[fr].cy, a.right[fr].cy);
            }
        }

        assert!(species_spec(SpeciesId::Tetra).glow.is_some());
        assert!(species_spec(SpeciesId::Lantern).glow.is_some());
        assert!(species_spec(SpeciesId::Glowfin).glow.is_some());
        assert!(species_spec(SpeciesId::Puffer).puff);
    }

    #[test]
    fn puffed_pufferfish_generates_valid_pair() {
        let sp = species_spec(SpeciesId::Puffer);
        let pair_a = make_puffed(&sp, 9);
        let pair_b = make_puffed(&sp, 9);
        assert_eq!(pair_a.right.w, pair_a.left.w);
        assert_eq!(pair_a.right.h, pair_a.left.h);
        assert!(non_empty_pixels(&pair_a.right) > 50);
        assert_eq!(pair_a.right.px, pair_b.right.px);
        assert_eq!(pair_a.left.px, pair_b.left.px);
    }

    #[test]
    fn procedural_gen_species_covers_biomes_and_determinism() {
        for biome in [0usize, 1, 3, 6, 8] {
            for k in 0..8u32 {
                let seed =
                    (k.wrapping_mul(7919) ^ (biome as u32).wrapping_mul(104_729)).wrapping_add(17);
                let sp_a = gen_species(seed, biome);
                let sp_b = gen_species(seed, biome);
                assert_eq!(sp_a, sp_b);
                assert!(sp_a.generated);
                assert_eq!(sp_a.id, format!("g{seed}"));

                let mut rng_a = Rng::new(seed ^ 0x55AA);
                let mut rng_b = Rng::new(seed ^ 0x55AA);
                let fish_a = make_fish(&sp_a, &mut rng_a, 1.0);
                let fish_b = make_fish(&sp_b, &mut rng_b, 1.0);
                assert_eq!(fish_a.right.len(), 4);
                assert!(fish_a.w > 8 && fish_a.h > 6);
                assert!(non_empty_pixels(&fish_a.right[0]) > 10);
                assert_eq!(fish_a.right[0].px, fish_b.right[0].px);
            }
        }
    }

    #[test]
    fn all_10_jelly_kinds_generate_deterministically() {
        assert_eq!(JellyKind::ALL.len(), 10);
        for (idx, kind) in JellyKind::ALL.into_iter().enumerate() {
            let hue = 180.0 + idx as f64 * 17.0;
            let mut rng_a = Rng::new(500 + idx as u32);
            let mut rng_b = Rng::new(500 + idx as u32);
            let a = make_jelly(&mut rng_a, hue, Some(kind));
            let b = make_jelly(&mut rng_b, hue, Some(kind));

            assert_eq!(a.frames.len(), 6);
            assert_eq!(a.kind, kind);
            assert!(a.w >= 20 && a.h >= 12);
            assert_eq!((a.w, a.h, a.bh, a.grad), (b.w, b.h, b.bh, b.grad));
            for fr in 0..6 {
                assert!(a.frames[fr].jelly);
                assert_eq!(a.frames[fr].cy, Some(0));
                assert!(a.frames[fr].fa.is_some());
                assert!(a.frames[fr].lit.is_some());
                assert!(non_empty_pixels(&a.frames[fr]) > 15);
                assert_eq!(a.frames[fr].px, b.frames[fr].px);
            }
        }
    }

    #[test]
    fn all_11_special_creatures_generate_deterministically() {
        let expected_frames = [
            (CreatureKind::Turtle, 4usize),
            (CreatureKind::Manta, 6),
            (CreatureKind::Seahorse, 2),
            (CreatureKind::Crab, 2),
            (CreatureKind::Octopus, 4),
            (CreatureKind::Whale, 4),
            (CreatureKind::Snail, 1),
            (CreatureKind::Squid, 6),
            (CreatureKind::Cuttle, 6),
            (CreatureKind::Nautilus, 4),
            (CreatureKind::Mola, 6),
        ];
        assert_eq!(expected_frames.len(), CreatureKind::COUNT);

        for (idx, (kind, nf)) in expected_frames.into_iter().enumerate() {
            let hue = 25.0 + idx as f64 * 29.0;
            let mut rng_a = Rng::new(900 + idx as u32);
            let mut rng_b = Rng::new(900 + idx as u32);
            let a = make_creature(kind, &mut rng_a, hue);
            let b = make_creature(kind, &mut rng_b, hue);

            assert_eq!(a.right.len(), nf, "{kind:?}");
            assert_eq!(a.left.len(), nf, "{kind:?}");
            assert!(a.w >= 12 && a.h >= 10, "{kind:?} dims {}x{}", a.w, a.h);
            assert_eq!((a.w, a.h), (b.w, b.h));

            for fr in 0..nf {
                assert!(non_empty_pixels(&a.right[fr]) > 15, "{kind:?} frame {fr}");
                assert_eq!(a.right[fr].px, b.right[fr].px, "{kind:?} determinism");
                assert_eq!(a.left[fr].px, b.left[fr].px, "{kind:?} flip determinism");
            }
        }
    }
}
