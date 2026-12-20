//! Infinite tank world model, biomes, time-of-day blending, terrain shapes,
//! landforms, and 4-layer world streaming.
//!
//! Ported 1:1 from `e4_world.js` with deterministic instance-owned RNG and
//! caches (zero global mutable state).

use std::collections::{HashMap, VecDeque};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::sync::{Arc, OnceLock};

use fearless_simd::Level;

use crate::scene::builtin_states::parallel::{ThreadPool, thread_count};
use crate::scene::rv::{CpuSurface, DeviceTier};

use super::buildings::SubFrames;
use super::compose::ComposeRowScratch;
use super::core::{
    BiomeId, GradId, JellyKind, PlantKind, Rng, SpecialKind, Spr, bayer, clamp, fbm1, hash2, hex,
    lerp, pk, ramp, ridge1, sstep, vn1,
};
use super::creatures::{
    CreatureSpriteSet, FishSpriteSet, JellySpriteSet, PuffedSpritePair, SpeciesSpec,
    all_named_species, gen_species,
};

/// Fast deterministic 64-bit FNV-1a hash for compact integer cache keys.
#[inline]
pub fn hash_str(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in s.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Immutable procedural textures (`ray_tex` and `caus`) built once from fixed seed 77.
pub struct StaticTextures {
    pub ray_tex: Vec<f32>,
    pub caus: Vec<f32>,
}

pub fn static_textures() -> &'static StaticTextures {
    static TEX: OnceLock<StaticTextures> = OnceLock::new();
    TEX.get_or_init(|| {
        let mut r = Rng::new(77);
        let mut ray_tex = vec![0.0f32; 1024];
        for _ in 0..26 {
            let c = r.next() * 1024.0;
            let w = r.r(3.0, 16.0);
            let a = r.r(0.3, 1.0);
            for (i, slot) in ray_tex.iter_mut().enumerate() {
                let mut d = (i as f64 - c).abs();
                d = d.min(1024.0 - d);
                *slot += (a * (-(d * d) / (w * w)).exp()) as f32;
            }
        }
        for v in &mut ray_tex {
            *v = (*v * 0.7).min(1.0);
        }
        // Duplicate so any `w <= 1024` window starting at `i & 1023` is contiguous for SIMD.
        ray_tex.extend_from_within(..1024);
        let mut caus = vec![0.0f32; 64 * 64];
        let mut pts = Vec::with_capacity(14);
        for _ in 0..14 {
            pts.push((r.next() * 64.0, r.next() * 64.0));
        }
        for y in 0..64 {
            for x in 0..64 {
                let mut d1 = 1e9_f64;
                let mut d2 = 1e9_f64;
                for &(px, py) in &pts {
                    for oy in [-64.0, 0.0, 64.0] {
                        for ox in [-64.0, 0.0, 64.0] {
                            let d = (x as f64 - px - ox).hypot(y as f64 - py - oy);
                            if d < d1 {
                                d2 = d1;
                                d1 = d;
                            } else if d < d2 {
                                d2 = d;
                            }
                        }
                    }
                }
                caus[y * 64 + x] = clamp(1.0 - (d2 - d1) / 4.5, 0.0, 1.0).powf(2.2) as f32;
            }
        }
        StaticTextures { ray_tex, caus }
    })
}

/// Power-of-2 ring buffer width for 1D scrolling terrain/ridge/ceiling caches.
/// Must exceed max art width (T3 = 481 < 512).
pub const COL_RING: usize = 512;
pub const COL_RING_MASK: usize = COL_RING - 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RidgeColKey {
    pub wx: i32,
    pub c_a: u8,
    pub c_b: u8,
    pub c_t_bits: u32,
    pub c_cover_bits: u32,
}

impl Default for RidgeColKey {
    fn default() -> Self {
        Self {
            wx: i32::MIN,
            c_a: 0,
            c_b: 0,
            c_t_bits: 0,
            c_cover_bits: 0,
        }
    }
}

/// Instance-owned 1D scrolling column caches for ground, 3 ridge layers, and ceiling.
/// Pixel planes are stored **row-major** (`y * COL_RING + slot`) so steady-state
/// copies into row-major framebuffers (`y * w + x`) are sequential in L1 cache.
pub struct TerrainColumnCache {
    pub h: usize,
    // Ground columns (row-major: `y * COL_RING + slot`)
    pub g_key: Vec<i32>,
    pub g_ystart: Vec<u16>,
    pub g_px: Vec<u32>,
    pub g_lit: Vec<u8>,
    pub g_anim: Vec<Vec<u16>>,
    // Ridge columns (3 parallax layers, row-major: `y * COL_RING + slot`)
    pub r_key: [Vec<RidgeColKey>; 3],
    pub r_top: [Vec<u16>; 3],
    pub r_cy: [Vec<u16>; 3],
    pub r_rp1: [Vec<u32>; 3],
    pub r_px: [Vec<u32>; 3],
    // Ceiling columns (row-major: `y * COL_RING + slot`)
    pub c_key: Vec<i32>,
    pub c_cy: Vec<i16>,
    pub c_px: Vec<u32>,
    // Reusable per-screen-column scratch for row-major blits
    pub scr_top: Vec<u16>,
    pub scr_cy: Vec<u16>,
    pub scr_rp1: Vec<u32>,
    pub scr_c_cy: Vec<i16>,
}

impl TerrainColumnCache {
    pub fn new() -> Self {
        Self {
            h: 0,
            g_key: vec![i32::MIN; COL_RING],
            g_ystart: vec![0; COL_RING],
            g_px: Vec::new(),
            g_lit: Vec::new(),
            g_anim: vec![Vec::new(); COL_RING],
            r_key: std::array::from_fn(|_| vec![RidgeColKey::default(); COL_RING]),
            r_top: std::array::from_fn(|_| vec![0; COL_RING]),
            r_cy: std::array::from_fn(|_| vec![0; COL_RING]),
            r_rp1: std::array::from_fn(|_| vec![0; COL_RING]),
            r_px: std::array::from_fn(|_| Vec::new()),
            c_key: vec![i32::MIN; COL_RING],
            c_cy: vec![-1; COL_RING],
            c_px: Vec::new(),
            scr_top: Vec::new(),
            scr_cy: Vec::new(),
            scr_rp1: Vec::new(),
            scr_c_cy: Vec::new(),
        }
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        if self.h != h {
            self.h = h;
            let sz = COL_RING * h;
            self.g_px.resize(sz, 0);
            self.g_lit.resize(sz, 0);
            for pixels in &mut self.r_px {
                pixels.resize(sz, 0);
            }
            self.c_px.resize(sz, 0);
        }
        if self.scr_top.len() != w {
            self.scr_top.resize(w, 0);
            self.scr_cy.resize(w, 0);
            self.scr_rp1.resize(w, 0);
            self.scr_c_cy.resize(w, -1);
        }
        self.invalidate();
    }

    pub fn invalidate(&mut self) {
        self.g_key.fill(i32::MIN);
        for a in &mut self.g_anim {
            a.clear();
        }
        for keys in &mut self.r_key {
            keys.fill(RidgeColKey::default());
        }
        self.c_key.fill(i32::MIN);
    }
}

// Musical event types matching `EV` in `e4_world.js`.
pub const EV_KICK: u8 = 0;
pub const EV_SNARE: u8 = 1;
pub const EV_HAT: u8 = 2;
pub const EV_ACCENT: u8 = 3;

/// Width of the blend between two biomes, in main-layer pixels (`TW`).
pub const TW: f64 = 300.0;

/// Terrain profile archetype per biome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainShape {
    Dune,
    Mound,
    Rocky,
    Spiky,
    Terrace,
    Slope,
}

/// Landform archetype in `FORMS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum FormKind {
    Mesa = 0,
    Spire = 1,
    Twin = 2,
    Hills = 3,
    Basin = 4,
    None = 5,
}

pub const FORMS: [FormKind; 8] = [
    FormKind::Mesa,
    FormKind::Spire,
    FormKind::Twin,
    FormKind::Hills,
    FormKind::Basin,
    FormKind::None,
    FormKind::Mesa,
    FormKind::Spire,
];

/// Static biome definition (`BIOMES` in `e4_world.js`).
#[derive(Clone, Debug)]
pub struct BiomeDef {
    pub id: BiomeId,
    pub forms: [f64; 6],
    pub base: f64,
    pub amp: f64,
    pub drop: f64,
    pub shape: TerrainShape,
    pub water: [f64; 3],
    pub sun: f64,
    pub top: Vec<u32>,
    pub body: Vec<u32>,
    pub speck: Vec<u32>,
    pub rock: Vec<u32>,
}

fn mk_hex(arr: &[&str]) -> Vec<u32> {
    arr.iter().map(|s| hex(s)).collect()
}

pub fn build_biomes() -> Vec<BiomeDef> {
    vec![
        BiomeDef {
            id: BiomeId::Meadow,
            forms: [0.25, 0.0, 0.0, 1.0, 0.6, 0.0],
            base: 0.865,
            amp: 0.07,
            drop: 0.0,
            shape: TerrainShape::Dune,
            water: [1.16, 1.03, 1.06],
            sun: 1.0,
            top: mk_hex(&["#f8dfa0", "#efcd84"]),
            body: mk_hex(&["#9a7444", "#bf9656", "#d6ae6a", "#e6c482"]),
            speck: mk_hex(&["#fff0c8", "#a27a4a", "#f2d49a", "#e8a070"]),
            rock: ramp(32.0, 0.25, 0.5, 5, 0.42),
        },
        BiomeDef {
            id: BiomeId::Reef,
            forms: [0.9, 0.0, 0.8, 0.6, 0.0, 0.0],
            base: 0.87,
            amp: 0.15,
            drop: 0.0,
            shape: TerrainShape::Mound,
            water: [0.53, 1.16, 1.06],
            sun: 1.0,
            top: mk_hex(&["#fdf4ea", "#f2e2d0"]),
            body: mk_hex(&["#a08c86", "#c8b6ac", "#e2d2c6", "#f2e6da"]),
            speck: mk_hex(&["#ff8aa8", "#ffffff", "#8ab4ff", "#ffd07a", "#b48aff"]),
            rock: ramp(18.0, 0.3, 0.55, 5, 0.42),
        },
        BiomeDef {
            id: BiomeId::Kelp,
            forms: [1.0, 1.0, 0.9, 0.0, 0.0, 0.0],
            base: 0.87,
            amp: 0.2,
            drop: 0.0,
            shape: TerrainShape::Rocky,
            water: [0.97, 0.90, 0.64],
            sun: 0.92,
            top: mk_hex(&["#7d8c6a", "#5f6e52"]),
            body: mk_hex(&["#363d44", "#4b545c", "#5e6870", "#727d84"]),
            speck: mk_hex(&["#8b969e", "#2c3238", "#6a7a5a"]),
            rock: ramp(205.0, 0.12, 0.42, 5, 0.42),
        },
        BiomeDef {
            id: BiomeId::Cave,
            forms: [0.8, 0.9, 0.8, 0.0, 0.0, 0.0],
            base: 0.87,
            amp: 0.13,
            drop: 0.0,
            shape: TerrainShape::Mound,
            water: [0.66, 0.81, 0.71],
            sun: 1.0,
            top: mk_hex(&["#6fbf4a", "#4f9a3a", "#3a7a30"]),
            body: mk_hex(&["#3a3346", "#4c4458", "#5e556c", "#6e6680"]),
            speck: mk_hex(&["#6b6274", "#2a3a2a", "#ff9ad8"]),
            rock: ramp(275.0, 0.14, 0.32, 5, 0.38),
        },
        BiomeDef {
            id: BiomeId::Vents,
            forms: [0.0, 1.1, 1.0, 0.0, 0.8, 0.0],
            base: 0.87,
            amp: 0.24,
            drop: 0.0,
            shape: TerrainShape::Spiky,
            water: [2.16, 0.62, 0.45],
            sun: 0.8,
            top: mk_hex(&["#4a4248", "#3a3438"]),
            body: mk_hex(&["#1c191e", "#26222a", "#2f2a33", "#39333d"]),
            speck: mk_hex(&["#ff6a2a", "#4a4450", "#ffb04a"]),
            rock: ramp(260.0, 0.1, 0.22, 5, 0.3),
        },
        BiomeDef {
            id: BiomeId::Ruins,
            forms: [1.0, 0.0, 0.4, 0.5, 0.0, 0.0],
            base: 0.865,
            amp: 0.09,
            drop: 0.0,
            shape: TerrainShape::Terrace,
            water: [3.00, 0.65, 0.88],
            sun: 1.0,
            top: mk_hex(&["#fad0e2", "#f0bad4"]),
            body: mk_hex(&["#9a6488", "#c288aa", "#daa4c2", "#ecc0d6"]),
            speck: mk_hex(&["#ffffff", "#ff8ac0", "#c8a0ff", "#8a5a7a"]),
            rock: ramp(285.0, 0.16, 0.62, 5, 0.42),
        },
        BiomeDef {
            id: BiomeId::Zen,
            forms: [0.3, 0.55, 0.0, 0.8, 0.0, 0.0],
            base: 0.87,
            amp: 0.1,
            drop: 0.0,
            shape: TerrainShape::Slope,
            water: [1.38, 1.07, 0.55],
            sun: 1.0,
            top: mk_hex(&["#dcf0b4", "#c8e29a"]),
            body: mk_hex(&["#6c8e58", "#94b47a", "#b4cf96", "#cce0ae"]),
            speck: mk_hex(&["#f4f8e0", "#7a9a6a"]),
            rock: ramp(165.0, 0.16, 0.52, 5, 0.42),
        },
        BiomeDef {
            id: BiomeId::Wreck,
            forms: [0.0, 0.0, 0.5, 0.7, 0.8, 0.0],
            base: 0.87,
            amp: 0.1,
            drop: 0.0,
            shape: TerrainShape::Dune,
            water: [0.69, 0.63, 0.69],
            sun: 0.85,
            top: mk_hex(&["#cdb890", "#b8a37a"]),
            body: mk_hex(&["#5a4c3a", "#76664e", "#8e7c60", "#a08e70"]),
            speck: mk_hex(&["#d8c8a0", "#4a3e30", "#c0a040"]),
            rock: ramp(220.0, 0.1, 0.42, 5, 0.42),
        },
        BiomeDef {
            id: BiomeId::Abyss,
            forms: [0.0, 1.2, 0.9, 0.0, 0.9, 0.0],
            base: 0.9,
            amp: 0.22,
            drop: 0.16,
            shape: TerrainShape::Spiky,
            water: [0.72, 0.35, 0.85],
            sun: 0.45,
            top: mk_hex(&["#4a4a6a", "#3a3a58"]),
            body: mk_hex(&["#14141f", "#1c1c2a", "#242436", "#2e2e44"]),
            speck: mk_hex(&["#6ae8ff", "#c08aff", "#3a3a50"]),
            rock: ramp(245.0, 0.22, 0.36, 5, 0.34),
        },
        BiomeDef {
            id: BiomeId::Toon,
            forms: [0.0, 0.0, 0.3, 1.0, 0.6, 0.0],
            base: 0.87,
            amp: 0.1,
            drop: 0.0,
            shape: TerrainShape::Dune,
            water: [0.5, 1.16, 1.42],
            sun: 1.08,
            top: mk_hex(&["#fbf3d2", "#f3e4b2"]),
            body: mk_hex(&["#cbb789", "#e0cfa0", "#eee0b6", "#f8eecc"]),
            speck: mk_hex(&[
                "#ff6f91", "#4ec4ff", "#ffd24a", "#8f6cff", "#3fd09a", "#ff9a4a",
            ]),
            rock: ramp(268.0, 0.38, 0.56, 5, 0.42),
        },
    ]
}

// ---------------------------------------------------------------------------
// Time-of-day presets (`TOD` in `e4_world.js`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct TodPreset {
    pub sky_t: [f64; 3],
    pub sky_b: [f64; 3],
    pub w_t: [f64; 3],
    pub w_d: [f64; 3],
    pub sun: [f64; 3],
    pub amb_t: f64,
    pub amb_b: f64,
    pub ray: f64,
    pub caus: f64,
    pub glow: f64,
    pub stars: f64,
    pub slant: f64,
}

pub const TOD_DAY: TodPreset = TodPreset {
    sky_t: [92.0, 168.0, 236.0],
    sky_b: [190.0, 228.0, 246.0],
    w_t: [64.0, 172.0, 204.0],
    w_d: [10.0, 52.0, 92.0],
    sun: [255.0, 246.0, 220.0],
    amb_t: 1.06,
    amb_b: 0.52,
    ray: 0.55,
    caus: 0.5,
    glow: 0.3,
    stars: 0.0,
    slant: 0.32,
};

pub const TOD_DUSK: TodPreset = TodPreset {
    sky_t: [64.0, 54.0, 128.0],
    sky_b: [252.0, 150.0, 104.0],
    w_t: [82.0, 104.0, 150.0],
    w_d: [18.0, 24.0, 62.0],
    sun: [255.0, 172.0, 112.0],
    amb_t: 0.86,
    amb_b: 0.34,
    ray: 0.55,
    caus: 0.25,
    glow: 0.72,
    stars: 0.25,
    slant: 0.62,
};

pub const TOD_NIGHT: TodPreset = TodPreset {
    sky_t: [8.0, 10.0, 32.0],
    sky_b: [30.0, 40.0, 92.0],
    w_t: [26.0, 62.0, 118.0],
    w_d: [6.0, 16.0, 44.0],
    sun: [150.0, 178.0, 240.0],
    amb_t: 0.52,
    amb_b: 0.22,
    ray: 0.24,
    caus: 0.1,
    glow: 1.0,
    stars: 1.0,
    slant: 0.2,
};

pub const TOD_DAWN: TodPreset = TodPreset {
    sky_t: [70.0, 98.0, 170.0],
    sky_b: [255.0, 194.0, 172.0],
    w_t: [76.0, 138.0, 178.0],
    w_d: [14.0, 38.0, 80.0],
    sun: [255.0, 206.0, 176.0],
    amb_t: 0.9,
    amb_b: 0.4,
    ray: 0.48,
    caus: 0.32,
    glow: 0.55,
    stars: 0.1,
    slant: -0.5,
};

#[derive(Clone, Copy, Debug)]
pub struct TodWeights {
    pub day: f64,
    pub dusk: f64,
    pub night: f64,
    pub dawn: f64,
}

impl Default for TodWeights {
    fn default() -> Self {
        Self {
            day: 1.0,
            dusk: 0.0,
            night: 0.0,
            dawn: 0.0,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct TodMixed {
    pub sky_t: [f64; 3],
    pub sky_b: [f64; 3],
    pub w_t: [f64; 3],
    pub w_d: [f64; 3],
    pub sun: [f64; 3],
    pub amb_t: f64,
    pub amb_b: f64,
    pub ray: f64,
    pub caus: f64,
    pub glow: f64,
    pub stars: f64,
    pub slant: f64,
    pub w: TodWeights,
}

impl Default for TodMixed {
    fn default() -> Self {
        tod_mix(TodWeights::default())
    }
}

pub fn tod_mix(w: TodWeights) -> TodMixed {
    let mix1 = |a: f64, b: f64, c: f64, d: f64| a * w.day + b * w.dusk + c * w.night + d * w.dawn;
    let mix3 = |a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]| {
        [
            mix1(a[0], b[0], c[0], d[0]),
            mix1(a[1], b[1], c[1], d[1]),
            mix1(a[2], b[2], c[2], d[2]),
        ]
    };
    TodMixed {
        sky_t: mix3(
            TOD_DAY.sky_t,
            TOD_DUSK.sky_t,
            TOD_NIGHT.sky_t,
            TOD_DAWN.sky_t,
        ),
        sky_b: mix3(
            TOD_DAY.sky_b,
            TOD_DUSK.sky_b,
            TOD_NIGHT.sky_b,
            TOD_DAWN.sky_b,
        ),
        w_t: mix3(TOD_DAY.w_t, TOD_DUSK.w_t, TOD_NIGHT.w_t, TOD_DAWN.w_t),
        w_d: mix3(TOD_DAY.w_d, TOD_DUSK.w_d, TOD_NIGHT.w_d, TOD_DAWN.w_d),
        sun: mix3(TOD_DAY.sun, TOD_DUSK.sun, TOD_NIGHT.sun, TOD_DAWN.sun),
        amb_t: mix1(
            TOD_DAY.amb_t,
            TOD_DUSK.amb_t,
            TOD_NIGHT.amb_t,
            TOD_DAWN.amb_t,
        ),
        amb_b: mix1(
            TOD_DAY.amb_b,
            TOD_DUSK.amb_b,
            TOD_NIGHT.amb_b,
            TOD_DAWN.amb_b,
        ),
        ray: mix1(TOD_DAY.ray, TOD_DUSK.ray, TOD_NIGHT.ray, TOD_DAWN.ray),
        caus: mix1(TOD_DAY.caus, TOD_DUSK.caus, TOD_NIGHT.caus, TOD_DAWN.caus),
        glow: mix1(TOD_DAY.glow, TOD_DUSK.glow, TOD_NIGHT.glow, TOD_DAWN.glow),
        stars: mix1(
            TOD_DAY.stars,
            TOD_DUSK.stars,
            TOD_NIGHT.stars,
            TOD_DAWN.stars,
        ),
        slant: mix1(
            TOD_DAY.slant,
            TOD_DUSK.slant,
            TOD_NIGHT.slant,
            TOD_DAWN.slant,
        ),
        w,
    }
}

// ---------------------------------------------------------------------------
// World objects, schools, specials, particles, and caches
// ---------------------------------------------------------------------------

/// Audio envelope levels fed into the aquarium simulation.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct AudioLevels {
    pub bass: f64,
    pub mid: f64,
    pub high: f64,
    pub energy: f64,
}

impl Default for AudioLevels {
    fn default() -> Self {
        Self {
            bass: 0.0,
            mid: 0.0,
            high: 0.0,
            energy: 0.35,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BiomeSeg {
    pub start: f64,
    pub b: usize,
    pub len: f64,
    pub lm: bool,
}

/// The 7 music-triggered object reactions (`R_*` in `e5_life.js`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ReactKind {
    #[default]
    None,
    Open,
    Retract,
    Pop,
    Pulse,
    Tilt,
    Vent,
    Stone,
}

/// Main-layer, ceiling, or parallax decor/plant object.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct WorldObj {
    pub x: f64,
    pub bi: usize,
    pub w: usize,
    pub h: usize,
    pub row: u8,
    pub is_ceil: bool,
    pub trig: i8,
    pub big: bool,
    pub sway: f64,
    pub sink: i32,
    pub lm: bool,
    pub vent: bool,
    pub coin: bool,
    pub spr: Option<Spr>,
    pub alt: Option<Spr>,
    pub pl: Option<PlantKind>,
    pub pl_n: usize,
    pub pl_h: i32,
    pub pl_hue: f64,
    pub pl_seed: u32,
    pub pl_glow: bool,
    pub pl_cold: bool,
    pub react: ReactKind,
    // Dynamic animation state
    pub g: f64,
    pub armed: bool,
    pub t0: f64,
    pub gy: Option<i32>,
    pub cy: Option<i32>,
    pub top_y: Option<f64>,
    pub open_t: Option<f64>,
    pub ret: f64,
    pub pop: f64,
    pub pulse: f64,
    pub tilt: f64,
    pub burst: f64,
    pub hk: f64,
    pub cur: Option<f64>,
    pub cf: u64,
    pub sx_cached: f64,
    pub gy_cached: i32,
    pub fr_cached: u64,
    pub ridge_bi: i8,
}

impl Default for WorldObj {
    fn default() -> Self {
        Self {
            x: 0.0,
            bi: 0,
            w: 0,
            h: 0,
            row: 1,
            is_ceil: false,
            trig: EV_SNARE as i8,
            big: false,
            sway: 0.0,
            sink: 0,
            lm: false,
            vent: false,
            coin: false,
            spr: None,
            alt: None,
            pl: None,
            pl_n: 0,
            pl_h: 0,
            pl_hue: 0.0,
            pl_seed: 1,
            pl_glow: false,
            pl_cold: false,
            react: ReactKind::None,
            g: 0.0,
            armed: false,
            t0: -9.0,
            gy: None,
            cy: None,
            top_y: None,
            open_t: None,
            ret: 0.0,
            pop: 0.0,
            pulse: 0.0,
            tilt: 0.0,
            burst: 0.0,
            hk: 0.0,
            cur: None,
            cf: 0,
            sx_cached: 0.0,
            gy_cached: 0,
            fr_cached: 0,
            ridge_bi: -1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FishMember {
    pub ox: f64,
    pub oy: f64,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub ph: f64,
    pub k: f64,
    pub jit: f64,
    pub puff_t: f64,
}

#[derive(Clone, Debug)]
pub struct School {
    pub sp: SpeciesSpec,
    pub set: Arc<FishSpriteSet>,
    pub z: f64,
    pub dir: f64,
    pub spd: f64,
    pub n: usize,
    pub cx: f64,
    pub cy: f64,
    pub yr: f64,
    pub ph: f64,
    pub burst: f64,
    pub dart: f64,
    pub glint: f64,
    pub seen: bool,
    pub members: Vec<FishMember>,
}

#[derive(Clone, Debug)]
pub enum SpecialSprites {
    Creature(Arc<CreatureSpriteSet>),
    Jelly(Arc<JellySpriteSet>),
    Sub(Arc<SubFrames>),
    None,
}

impl SpecialSprites {
    #[allow(dead_code)]
    pub fn width(&self) -> f64 {
        match self {
            Self::Creature(s) => s.w as f64,
            Self::Jelly(s) => s.w as f64,
            Self::Sub(s) => s.w as f64,
            Self::None => 40.0,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SpecialCreature {
    pub k: SpecialKind,
    pub x: f64,
    pub lx: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub ph: f64,
    pub born: f64,
    pub ground: bool,
    pub hover: f64,
    pub rate: f64,
    pub squeeze: f64,
    pub hue: f64,
    pub seg_n: usize,
    pub sprites: SpecialSprites,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartKind {
    Bub,
    Puff,
    Smoke,
    Spark,
    Plank,
    Twk,
    Spore,
}

#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub k: PartKind,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub life: f64,
    pub max: f64,
    pub r: u8,
    pub ph: f64,
    pub c: u32,
    pub hot: bool,
    pub hue: u8,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct SnowFlake {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub s: f64,
    pub ph: f64,
}

/// 11 designed light gradient stops (`GRADS` in `e6_render.js`).
pub const GRAD_STOPS: [[[f64; 3]; 4]; GradId::COUNT] = [
    // Lamp
    [
        [255.0, 247.0, 228.0],
        [255.0, 222.0, 160.0],
        [255.0, 168.0, 84.0],
        [196.0, 92.0, 44.0],
    ],
    // Gold
    [
        [255.0, 253.0, 232.0],
        [255.0, 234.0, 140.0],
        [238.0, 182.0, 52.0],
        [150.0, 104.0, 24.0],
    ],
    // Ember
    [
        [255.0, 238.0, 214.0],
        [255.0, 178.0, 96.0],
        [236.0, 86.0, 42.0],
        [140.0, 30.0, 34.0],
    ],
    // Berry
    [
        [255.0, 244.0, 178.0],
        [255.0, 206.0, 84.0],
        [240.0, 140.0, 36.0],
        [176.0, 72.0, 22.0],
    ],
    // Bio
    [
        [232.0, 255.0, 252.0],
        [140.0, 242.0, 236.0],
        [44.0, 178.0, 214.0],
        [22.0, 76.0, 160.0],
    ],
    // Rose
    [
        [255.0, 240.0, 250.0],
        [255.0, 176.0, 228.0],
        [204.0, 94.0, 206.0],
        [104.0, 48.0, 156.0],
    ],
    // Crystal
    [
        [250.0, 238.0, 255.0],
        [214.0, 160.0, 255.0],
        [140.0, 86.0, 232.0],
        [62.0, 40.0, 150.0],
    ],
    // Moss
    [
        [240.0, 255.0, 228.0],
        [170.0, 250.0, 146.0],
        [62.0, 198.0, 120.0],
        [20.0, 104.0, 90.0],
    ],
    // Lure
    [
        [255.0, 255.0, 240.0],
        [204.0, 250.0, 255.0],
        [92.0, 172.0, 255.0],
        [40.0, 76.0, 196.0],
    ],
    // Cold
    [
        [255.0, 255.0, 255.0],
        [222.0, 238.0, 255.0],
        [140.0, 182.0, 240.0],
        [58.0, 92.0, 168.0],
    ],
    // Coral
    [
        [255.0, 238.0, 240.0],
        [255.0, 158.0, 176.0],
        [228.0, 82.0, 114.0],
        [132.0, 40.0, 84.0],
    ],
];

fn build_grad_luts() -> [[f32; 64 * 3]; GradId::COUNT] {
    let mut luts = [[0.0f32; 64 * 3]; GradId::COUNT];
    let pos = [0.0, 0.08, 0.3, 1.0];
    for (gi, st) in GRAD_STOPS.iter().enumerate() {
        for j in 0..64 {
            let u = (j as f64 / 63.0).sqrt();
            let intensity = 0.45 * (-(u / 0.07).powi(2)).exp()
                + 0.36 * (-(u / 0.3).powi(2)).exp()
                + 0.3 * (-(u / 0.66).powi(2)).exp();
            let fade = if u > 0.8 { (1.0 - u) / 0.2 } else { 1.0 };
            let mut a = 0usize;
            while a < 2 && u > pos[a + 1] {
                a += 1;
            }
            let w = clamp((u - pos[a]) / (pos[a + 1] - pos[a]), 0.0, 1.0);
            let t = w * w * (3.0 - 2.0 * w);
            for c in 0..3 {
                luts[gi][j * 3 + c] =
                    ((st[a][c] + (st[a + 1][c] - st[a][c]) * t) * intensity * fade) as f32;
            }
        }
    }
    luts
}

fn build_coin_spr() -> Spr {
    let mut s = Spr::new(5, 3);
    let g = ramp(45.0, 0.95, 0.6, 3, 0.4);
    s.px = vec![
        0, g[1], g[2], g[1], 0, g[0], g[2], g[2], g[1], g[0], 0, g[0], g[1], g[0], 0,
    ];
    s.lit = Some(vec![60u8; 15]);
    s
}

/// Instance-owned sprite, species, plant-ramp, and light-LUT caches.
pub struct AquariumCaches {
    pub fish_sets: HashMap<(u64, i32, u32), (bool, Arc<FishSpriteSet>)>,
    pub gen_fish_n: usize,
    pub gen_species: HashMap<u32, SpeciesSpec>,
    pub gen_species_order: VecDeque<u32>,
    pub creatures: HashMap<(SpecialKind, u32), Arc<CreatureSpriteSet>>,
    pub jellies: HashMap<(JellyKind, u32, u32), Arc<JellySpriteSet>>,
    pub subs: HashMap<u32, Arc<SubFrames>>,
    pub puffed: HashMap<(u64, i32), Arc<PuffedSpritePair>>,
    pub plant_ramps: HashMap<(i32, i32, i32, u8), [u32; 5]>,
    pub coin_spr: Spr,
    pub named_species: Vec<SpeciesSpec>,
    pub grad_lut: [[f32; 64 * 3]; GradId::COUNT],
}

impl AquariumCaches {
    pub fn new() -> Self {
        Self {
            fish_sets: HashMap::new(),
            gen_fish_n: 0,
            gen_species: HashMap::new(),
            gen_species_order: VecDeque::new(),
            creatures: HashMap::new(),
            jellies: HashMap::new(),
            subs: HashMap::new(),
            puffed: HashMap::new(),
            plant_ramps: HashMap::new(),
            coin_spr: build_coin_spr(),
            named_species: all_named_species(),
            grad_lut: build_grad_luts(),
        }
    }

    #[inline]
    pub fn plant_ramp(&mut self, h: f64, s: f64, l: f64, n: usize) -> [u32; 5] {
        let key = (
            (h * 10.0).round() as i32,
            (s * 100.0).round() as i32,
            (l * 100.0).round() as i32,
            n as u8,
        );
        *self.plant_ramps.entry(key).or_insert_with(|| {
            let v = ramp(h, s, l, n, 0.5);
            let mut arr = [0u32; 5];
            for (i, &c) in v.iter().take(5).enumerate() {
                arr[i] = c;
            }
            arr
        })
    }

    pub fn gen_species_for(&mut self, seed: u32, region: i32, k: i32, bi: usize) -> SpeciesSpec {
        let id = seed.wrapping_mul(7919)
            ^ (region as u32).wrapping_mul(104_729)
            ^ (k as u32).wrapping_mul(1_299_709)
            ^ (bi as u32).wrapping_mul(15_485_863);
        if let Some(sp) = self.gen_species.get(&id) {
            return sp.clone();
        }
        let sp = gen_species(id, bi);
        self.gen_species.insert(id, sp.clone());
        self.gen_species_order.push_back(id);
        while self.gen_species.len() > 200 {
            if let Some(old) = self.gen_species_order.pop_front() {
                self.gen_species.remove(&old);
            } else {
                break;
            }
        }
        sp
    }

    pub fn get_or_insert_fish<F: FnOnce() -> FishSpriteSet>(
        &mut self,
        key: (u64, i32, u32),
        is_gen: bool,
        make: F,
    ) -> Arc<FishSpriteSet> {
        if let Some((_, v)) = self.fish_sets.get(&key) {
            return Arc::clone(v);
        }
        let v = Arc::new(make());
        self.fish_sets.insert(key, (is_gen, Arc::clone(&v)));
        if is_gen {
            self.gen_fish_n += 1;
            if self.gen_fish_n > 260 {
                self.gen_fish_n = 0;
                self.fish_sets.retain(|_, (g, _)| !*g);
                self.fish_sets.insert(key, (true, Arc::clone(&v)));
            }
        }
        v
    }
}

/// Packed point light entry emitted during rendering.
#[derive(Clone, Copy, Debug)]
pub struct PointLight {
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub grad: GradId,
    pub i: f64,
}

/// Complete procedural aquarium engine state.
pub struct Aquarium {
    pub seed: u32,
    pub sim_rng: Rng,
    pub w: usize,
    pub h: usize,
    pub quality: f64,
    pub speed_mul: f64,
    /// The share by which a school is drawn nearer its centre this frame (`0.0` leaves it as it is).
    pub build_gather: f64,
    pub fixed_biome: i32,
    pub levels: AudioLevels,
    pub pending: Vec<(u8, f64)>,
    pub time: f64,
    pub wall: f64,
    pub cam_x: f64,
    pub cam_v: f64,

    // Biomes & world streaming
    pub biomes: Vec<BiomeDef>,
    pub segs: Vec<BiomeSeg>,
    pub prev_b: i32,
    pub energy_cells: HashMap<i32, f64>,
    pub objs: Vec<WorldObj>,
    pub back: Vec<WorldObj>,
    pub mid: Vec<WorldObj>,
    pub fg: Vec<WorldObj>,
    pub schools: Vec<School>,
    pub specials: Vec<SpecialCreature>,
    pub parts: Vec<Particle>,
    pub lights: Vec<PointLight>,
    pub gen_x: f64,
    pub back_gen: f64,
    pub mid_gen: f64,
    pub fg_gen: f64,
    pub waves: Vec<f64>,
    pub kind_x: HashMap<&'static str, f64>,
    pub flash: f64,
    pub bio_wave: f64,
    pub whale_cool: f64,
    pub manta_cool: f64,
    pub sub_cool: f64,
    pub serp_cool: f64,
    pub mola_cool: f64,
    pub snow: Vec<SnowFlake>,
    pub shoal_pts: Vec<Vec<[f64; 3]>>,

    // Smoothed musical envelopes
    pub e_s: f64,
    pub bass_s: f64,
    pub kick: f64,
    pub snare: f64,
    pub hat: f64,
    pub acc: f64,

    // Precomputed immutable procedural textures
    pub ray_tex: &'static [f32],
    pub caus: &'static [f32],

    // Time of day & per-frame derived lighting
    pub tod: TodMixed,
    pub sun_n: [f64; 3],
    pub night_k: f64,
    pub glow_n: f64,
    pub glow_a: f64,
    pub y_surf: i32,
    pub rf: u64,
    pub fg_draw: bool,
    pub fg_min_x: usize,
    pub fg_max_x: usize,
    pub fg_min_y: usize,
    pub fg_max_y: usize,

    // Framebuffers & per-column/row scratch
    pub col: Vec<u32>,
    pub fog: Vec<u8>,
    pub lit: Vec<u8>,
    pub fgm: Vec<u8>,
    pub lw: usize,
    pub lh: usize,
    pub lm_r: Vec<f32>,
    pub lm_g: Vec<f32>,
    pub lm_b: Vec<f32>,
    pub lm_has_light: bool,
    pub lm_row_x0: Vec<usize>,
    pub lm_row_x1: Vec<usize>,
    pub lx0: Vec<usize>,
    pub lwx: Vec<f32>,
    pub surf: Vec<i16>,
    pub ceil: Vec<i16>,
    pub g_top: Vec<i16>,
    pub g_form: Vec<f32>,
    pub push: Vec<f32>,
    pub c_a: Vec<u8>,
    pub c_b: Vec<u8>,
    pub c_t: Vec<f32>,
    pub c_sun: Vec<f32>,
    pub c_tint_r: Vec<f32>,
    pub c_tint_g: Vec<f32>,
    pub c_tint_b: Vec<f32>,
    pub c_cover: Vec<f32>,
    pub bayer_rows: [Vec<f32>; 4],
    pub row_water: Vec<f32>,
    pub row_amb: Vec<f32>,
    pub row_ray: Vec<f32>,
    pub row_caus: Vec<f32>,
    pub wob: Vec<i8>,
    pub vig: Vec<f32>,
    pub g_cache: Vec<i16>,
    pub g_key: Vec<i32>,
    pub c_cache: Vec<i16>,
    pub c_key: Vec<i32>,
    pub f_cache: Vec<f32>,
    pub f_key: Vec<i32>,
    pub kelp_x: Vec<f64>,
    pub kelp_y: Vec<f64>,
    pub serpent_pts: Vec<(f64, f64)>,
    pub weights_scratch: Vec<f64>,

    // Scrolling terrain column caches + SIMD/parallel runtime
    pub col_cache: TerrainColumnCache,
    pub bypass_col_cache: bool,
    pub compose_workers: Vec<ComposeRowScratch>,
    pub pool: ThreadPool,
    pub level: Level,
    pub tier: DeviceTier,

    // Instance-owned sprite/species/plant/LUT caches
    pub caches: AquariumCaches,
}

impl Aquarium {
    pub fn new(seed: u32) -> Self {
        let tex = static_textures();
        Self {
            seed,
            sim_rng: Rng::new(seed ^ 0xA90A_7EED),
            w: 0,
            h: 0,
            quality: 1.0,
            speed_mul: 1.0,
            build_gather: 0.0,
            fixed_biome: -1,
            levels: AudioLevels::default(),
            pending: Vec::new(),
            time: 0.0,
            wall: 0.0,
            cam_x: 0.0,
            cam_v: 12.0,
            biomes: build_biomes(),
            segs: Vec::new(),
            prev_b: -1,
            energy_cells: HashMap::new(),
            objs: Vec::new(),
            back: Vec::new(),
            mid: Vec::new(),
            fg: Vec::new(),
            schools: Vec::new(),
            specials: Vec::new(),
            parts: Vec::new(),
            lights: Vec::new(),
            gen_x: 0.0,
            back_gen: 0.0,
            mid_gen: 0.0,
            fg_gen: 0.0,
            waves: Vec::new(),
            kind_x: HashMap::new(),
            flash: 0.0,
            bio_wave: -1.0,
            whale_cool: 0.0,
            manta_cool: 0.0,
            sub_cool: 0.0,
            serp_cool: 0.0,
            mola_cool: 0.0,
            snow: Vec::new(),
            shoal_pts: Vec::new(),
            e_s: 0.4,
            bass_s: 0.0,
            kick: 0.0,
            snare: 0.0,
            hat: 0.0,
            acc: 0.0,
            ray_tex: &tex.ray_tex,
            caus: &tex.caus,
            tod: TodMixed::default(),
            sun_n: [1.0, 1.0, 1.0],
            night_k: 0.0,
            glow_n: 0.3,
            glow_a: 0.5,
            y_surf: 10,
            rf: 0,
            fg_draw: false,
            fg_min_x: usize::MAX,
            fg_max_x: 0,
            fg_min_y: usize::MAX,
            fg_max_y: 0,
            col: Vec::new(),
            fog: Vec::new(),
            lit: Vec::new(),
            fgm: Vec::new(),
            lw: 0,
            lh: 0,
            lm_r: Vec::new(),
            lm_g: Vec::new(),
            lm_b: Vec::new(),
            lm_has_light: false,
            lm_row_x0: Vec::new(),
            lm_row_x1: Vec::new(),
            lx0: Vec::new(),
            lwx: Vec::new(),
            surf: Vec::new(),
            ceil: Vec::new(),
            g_top: Vec::new(),
            g_form: Vec::new(),
            push: Vec::new(),
            c_a: Vec::new(),
            c_b: Vec::new(),
            c_t: Vec::new(),
            c_sun: Vec::new(),
            c_tint_r: Vec::new(),
            c_tint_g: Vec::new(),
            c_tint_b: Vec::new(),
            c_cover: Vec::new(),
            bayer_rows: std::array::from_fn(|_| Vec::new()),
            row_water: Vec::new(),
            row_amb: Vec::new(),
            row_ray: Vec::new(),
            row_caus: Vec::new(),
            wob: Vec::new(),
            vig: Vec::new(),
            g_cache: vec![0; 8192],
            g_key: vec![i32::MIN; 8192],
            c_cache: vec![0; 8192],
            c_key: vec![i32::MIN; 8192],
            f_cache: vec![0.0; 8192],
            f_key: vec![i32::MIN; 8192],
            kelp_x: vec![0.0; 400],
            kelp_y: vec![0.0; 400],
            serpent_pts: Vec::with_capacity(64),
            weights_scratch: Vec::with_capacity(32),
            col_cache: TerrainColumnCache::new(),
            bypass_col_cache: false,
            compose_workers: Vec::new(),
            pool: ThreadPool::new(thread_count(DeviceTier::T2)),
            level: Level::new(),
            tier: DeviceTier::T2,
            caches: AquariumCaches::new(),
        }
    }

    pub fn set_tier(&mut self, tier: DeviceTier) {
        if self.tier != tier {
            self.tier = tier;
            let want = thread_count(tier);
            if self.pool.threads() != want {
                self.pool = ThreadPool::new(want);
            }
        }
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        if w == self.w && h == self.h && !self.col.is_empty() {
            return;
        }
        self.w = w;
        self.h = h;
        let n = w * h;
        self.col = vec![0u32; n];
        self.fog = vec![0u8; n];
        self.lit = vec![0u8; n];
        self.fgm = vec![0u8; n];

        self.lw = (w >> 1) + 2;
        self.lh = (h >> 1) + 2;
        let ln = self.lw * self.lh;
        self.lm_r = vec![0.0f32; ln];
        self.lm_g = vec![0.0f32; ln];
        self.lm_b = vec![0.0f32; ln];
        self.lm_has_light = false;
        self.lm_row_x0 = vec![self.lw; self.lh];
        self.lm_row_x1 = vec![0; self.lh];
        self.lx0 = vec![0usize; w];
        self.lwx = vec![0.0f32; w];
        for x in 0..w {
            let f = (x as f64 + 0.5) / 2.0 - 0.5 + 1.0;
            let i = f.floor().max(0.0) as usize;
            self.lx0[x] = i.min(self.lw.saturating_sub(2));
            self.lwx[x] = (f - i as f64) as f32;
        }

        self.surf = vec![0i16; w];
        self.ceil = vec![0i16; w];
        self.g_top = vec![0i16; w];
        self.g_form = vec![0.0f32; w];
        self.push = vec![0.0f32; w];
        self.c_a = vec![0u8; w];
        self.c_b = vec![0u8; w];
        self.c_t = vec![0.0f32; w];
        self.c_sun = vec![0.0f32; w];
        self.c_tint_r = vec![0.0f32; w];
        self.c_tint_g = vec![0.0f32; w];
        self.c_tint_b = vec![0.0f32; w];
        self.c_cover = vec![0.0f32; w];
        for (r, row) in self.bayer_rows.iter_mut().enumerate() {
            *row = (0..w).map(|x| bayer(x, r) as f32).collect();
        }

        self.row_water = vec![0.0f32; h * 3];
        self.row_amb = vec![0.0f32; h * 3];
        self.row_ray = vec![0.0f32; h];
        self.row_caus = vec![0.0f32; h];
        self.wob = vec![0i8; h];

        self.vig = vec![0.0f32; w + h];
        for (x, value) in self.vig[..w].iter_mut().enumerate() {
            let u = x as f64 / w as f64 * 2.0 - 1.0;
            *value = (1.0 - 0.18 * u.abs().powi(3)) as f32;
        }
        for y in 0..h {
            let u = y as f64 / h as f64 * 2.0 - 1.0;
            self.vig[w + y] = (1.0 - 0.22 * u.abs().powi(3)) as f32;
        }

        self.g_key.fill(i32::MIN);
        self.c_key.fill(i32::MIN);
        self.f_key.fill(i32::MIN);
        self.col_cache.resize(w, h);
        self.y_surf = 10.max((h as f64 * 0.085).round() as i32);
        self.reset(self.seed, true);
    }

    /// Reinitialize all dynamic simulation and cache state in place while
    /// preserving the resident `ThreadPool`, immutable biome definitions,
    /// gradient LUTs, and framebuffer capacity.
    pub fn reinit(&mut self, seed: u32) {
        self.seed = seed;
        self.sim_rng = Rng::new(seed ^ 0xA90A_7EED);
        self.w = 0;
        self.h = 0;
        self.quality = 1.0;
        self.speed_mul = 1.0;
        self.build_gather = 0.0;
        self.fixed_biome = -1;
        self.levels = AudioLevels::default();
        self.pending.clear();
        self.time = 0.0;
        self.wall = 0.0;
        self.cam_x = 0.0;
        self.cam_v = 12.0;
        self.segs.clear();
        self.prev_b = -1;
        self.energy_cells.clear();
        self.objs.clear();
        self.back.clear();
        self.mid.clear();
        self.fg.clear();
        self.schools.clear();
        self.specials.clear();
        self.parts.clear();
        self.lights.clear();
        self.gen_x = 0.0;
        self.back_gen = 0.0;
        self.mid_gen = 0.0;
        self.fg_gen = 0.0;
        self.waves.clear();
        self.kind_x.clear();
        self.flash = 0.0;
        self.bio_wave = -1.0;
        self.whale_cool = 0.0;
        self.manta_cool = 0.0;
        self.sub_cool = 0.0;
        self.serp_cool = 0.0;
        self.mola_cool = 0.0;
        self.snow.clear();
        self.shoal_pts.clear();
        self.e_s = 0.4;
        self.bass_s = 0.0;
        self.kick = 0.0;
        self.snare = 0.0;
        self.hat = 0.0;
        self.acc = 0.0;
        self.tod = TodMixed::default();
        self.sun_n = [1.0, 1.0, 1.0];
        self.night_k = 0.0;
        self.glow_n = 0.3;
        self.glow_a = 0.5;
        self.y_surf = 10;
        self.rf = 0;
        self.fg_draw = false;
        self.fg_min_x = usize::MAX;
        self.fg_max_x = 0;
        self.fg_min_y = usize::MAX;
        self.fg_max_y = 0;
        self.lm_has_light = false;
        self.g_key.fill(i32::MIN);
        self.c_key.fill(i32::MIN);
        self.f_key.fill(i32::MIN);
        self.col_cache.invalidate();
        self.caches.fish_sets.clear();
        self.caches.gen_fish_n = 0;
        self.caches.gen_species.clear();
        self.caches.gen_species_order.clear();
        self.caches.creatures.clear();
        self.caches.jellies.clear();
        self.caches.subs.clear();
        self.caches.puffed.clear();
        self.caches.plant_ramps.clear();
    }

    /// Clear only the dirty light-map spans written by the previous frame.
    #[inline]
    pub fn clear_lightmap(&mut self) {
        if !self.lm_has_light {
            return;
        }
        let lw = self.lw;
        let lh = self.lh;
        for y in 0..lh {
            let x0 = self.lm_row_x0[y];
            let x1 = self.lm_row_x1[y];
            if x0 <= x1 {
                let row = y * lw;
                self.lm_r[row + x0..=row + x1].fill(0.0);
                self.lm_g[row + x0..=row + x1].fill(0.0);
                self.lm_b[row + x0..=row + x1].fill(0.0);
                self.lm_row_x0[y] = lw;
                self.lm_row_x1[y] = 0;
            }
        }
        self.lm_has_light = false;
    }

    /// Clear only the foreground mask bounding box written by the previous frame.
    #[inline]
    pub fn clear_fgm(&mut self) {
        let w = self.w;
        let h = self.h;
        if self.fg_min_y <= self.fg_max_y && self.fg_min_x <= self.fg_max_x && self.fg_max_y < h {
            let x0 = self.fg_min_x;
            let x1 = self.fg_max_x.min(w.saturating_sub(1));
            for y in self.fg_min_y..=self.fg_max_y {
                let ro = y * w;
                self.fgm[ro + x0..=ro + x1].fill(0);
            }
        }
        self.fg_min_x = w;
        self.fg_max_x = 0;
        self.fg_min_y = h;
        self.fg_max_y = 0;
    }

    pub fn reset(&mut self, seed: u32, keep_cam: bool) {
        self.seed = seed;
        self.sim_rng = Rng::new(seed ^ 0xA90A_7EED);
        let cam_x = if keep_cam && self.cam_x != 0.0 {
            self.cam_x
        } else {
            0.0
        };
        self.cam_x = cam_x;
        self.cam_v = 12.0;
        let first_b = if self.fixed_biome >= 0 {
            (self.fixed_biome as usize) % BiomeId::COUNT
        } else {
            (Rng::new(self.seed).next() * BiomeId::COUNT as f64) as usize
        };
        self.segs = vec![BiomeSeg {
            start: -1e9,
            b: first_b,
            len: 1e9 + cam_x + 1300.0,
            lm: false,
        }];
        self.prev_b = -1;
        self.energy_cells.clear();
        self.objs.clear();
        self.back.clear();
        self.mid.clear();
        self.fg.clear();
        self.schools.clear();
        self.specials.clear();
        self.parts.clear();
        self.lights.clear();
        self.gen_x = (cam_x / 32.0).floor() * 32.0 - 64.0;
        self.back_gen = cam_x * 0.7 - 80.0;
        self.mid_gen = cam_x * 0.4 - 120.0;
        self.fg_gen = cam_x * 1.35 + 200.0;
        self.g_key.fill(i32::MIN);
        self.c_key.fill(i32::MIN);
        self.f_key.fill(i32::MIN);
        self.col_cache.invalidate();
        self.waves.clear();
        self.kind_x.clear();
        self.flash = 0.0;
        self.bio_wave = -1.0;
        self.whale_cool = 0.0;
        self.manta_cool = 0.0;
        self.sub_cool = 0.0;
        self.serp_cool = 0.0;
        self.mola_cool = 0.0;

        self.snow.clear();
        let mut r = Rng::new(self.seed ^ 0x51ed);
        let z_choices = [0.45, 0.7, 1.0, 1.25];
        for _ in 0..160 {
            self.snow.push(SnowFlake {
                x: r.next() * 2000.0,
                y: r.next(),
                z: *r.pick(&z_choices),
                s: r.next(),
                ph: r.next() * TAU,
            });
        }

        // Precompute distant shoal point clouds deterministically.
        self.shoal_pts.clear();
        let mut sr = Rng::new(self.seed ^ 0x5ea);
        for k in 0..3 {
            let mut pts = Vec::with_capacity(26 + k * 8);
            for _ in 0..(26 + k * 8) {
                let a = sr.next() * TAU;
                let d = sr.next().sqrt();
                pts.push([a.cos() * d, a.sin() * d, sr.next() * TAU]);
            }
            self.shoal_pts.push(pts);
        }

        if self.w > 0 {
            self.generate(true);
            for o in &mut self.objs {
                o.g = 1.0;
                o.armed = false;
            }
            self.spawn_initial_schools(7);
        }
    }

    // ------------------------------------------------------------------ biomes
    pub fn biome_at(&self, x: f64) -> (usize, usize, f64) {
        let s = &self.segs;
        if s.is_empty() {
            return (0, 0, 1.0);
        }
        let mut i = s.len() - 1;
        while i > 0 && s[i].start > x {
            i -= 1;
        }
        let cur = s[i];
        if i > 0 && x < cur.start + TW {
            let t = sstep(0.0, 1.0, (x - cur.start) / TW);
            return (s[i - 1].b, cur.b, t);
        }
        (cur.b, cur.b, 1.0)
    }

    #[inline]
    pub fn weight_of(&self, x: f64, bid: usize) -> f64 {
        let (a, b, t) = self.biome_at(x);
        (if a == bid { 1.0 - t } else { 0.0 }) + (if b == bid { t } else { 0.0 })
    }

    #[inline]
    pub fn frontier(&self) -> f64 {
        self.cam_x + self.w as f64 + 64.0
    }

    pub fn next_biome(&mut self) -> usize {
        if self.fixed_biome >= 0 {
            return (self.fixed_biome as usize) % BiomeId::COUNT;
        }
        let cur = self.segs.last().map_or(0, |s| s.b);
        let mut r = Rng::new(
            self.seed
                .wrapping_add((self.segs.len() as u32).wrapping_mul(7919)),
        );
        let mut b = (r.next() * BiomeId::COUNT as f64) as usize;
        while b == cur || b as i32 == self.prev_b {
            b = (r.next() * BiomeId::COUNT as f64) as usize;
        }
        self.prev_b = cur as i32;
        b
    }

    pub fn new_segment(&mut self, at: f64) {
        let Some(last) = self.segs.last() else {
            return;
        };
        if at - last.start < TW + 80.0 {
            return;
        }
        let mut r = Rng::new(
            self.seed
                .wrapping_add((self.segs.len() as u32).wrapping_mul(131)),
        );
        let b = self.next_biome();
        let len = r.r(520.0, 900.0);
        self.segs.push(BiomeSeg {
            start: at,
            b,
            len,
            lm: false,
        });
        if self.segs.len() > 12 {
            let drop_n = self.segs.len() - 12;
            self.segs.drain(0..drop_n);
        }
    }

    pub fn set_fixed_biome(&mut self, b: i32) {
        self.fixed_biome = b;
        self.col_cache.invalidate();
        self.f_key.fill(i32::MIN);
        if self.segs.is_empty() {
            return;
        }
        if self.w == 0 && b >= 0 {
            let bi = (b as usize) % BiomeId::COUNT;
            self.segs[0].b = bi;
            self.segs[0].len = 1e9;
            self.g_key.fill(i32::MIN);
            self.c_key.fill(i32::MIN);
            return;
        }
        let front = self.frontier();
        if b >= 0 {
            let bi = (b as usize) % BiomeId::COUNT;
            let len = self.segs.len();
            let last_start = self.segs[len - 1].start;
            if last_start > front - 8.0 && len > 1 {
                if self.segs[len - 2].b == bi {
                    self.segs.pop();
                    if let Some(prev) = self.segs.last_mut() {
                        prev.len = 1e9;
                    }
                } else if let Some(last) = self.segs.last_mut() {
                    last.b = bi;
                    last.len = 1e9;
                }
            } else if self.segs[len - 1].b == bi {
                self.segs[len - 1].len = 1e9;
            } else {
                self.segs.push(BiomeSeg {
                    start: (front + 8.0).max(last_start + TW + 80.0),
                    b: bi,
                    len: 1e9,
                    lm: false,
                });
            }
        } else if let Some(last) = self.segs.last_mut() {
            last.len = (front - last.start + 400.0).max(500.0);
        }
    }

    pub fn energy_at(&self, x: f64) -> f64 {
        let c = (x / 32.0).floor() as i32;
        let a = self.energy_cells.get(&c).copied().unwrap_or(0.45);
        let b = self.energy_cells.get(&(c + 1)).copied().unwrap_or(a);
        lerp(a, b, x / 32.0 - f64::from(c))
    }

    // ------------------------------------------------------------------ terrain
    pub fn bosses(&self, x: f64, cw: f64, s: u32, flat: f64, steep: f64, gaps: f64) -> f64 {
        let c = (x / cw).floor() as i32;
        let mut v = 0.0_f64;
        for k in (c - 2)..=(c + 2) {
            if gaps > 0.0 && hash2(k, 4, s) < gaps {
                continue;
            }
            let bx = (f64::from(k) + 0.2 + 0.6 * hash2(k, 1, s)) * cw;
            let bw = cw * (0.45 + 0.6 * hash2(k, 2, s));
            let bh = 0.35 + 0.65 * hash2(k, 3, s);
            let u = (x - bx).abs() / bw;
            if u >= 1.0 {
                continue;
            }
            let p = (1.0 - u.powf(2.0 + steep)).powf(0.5 + flat * 0.3);
            v = v.max(bh * p);
        }
        v
    }

    pub fn shape_of(&self, bi: usize, x: f64) -> f64 {
        let s = self.seed % 997;
        match self.biomes[bi].shape {
            TerrainShape::Dune => fbm1(x / 110.0, s, 3) * 0.8 + 0.2 * (x / 47.0).sin() * 0.5 + 0.1,
            TerrainShape::Mound => fbm1(x / 64.0, s + 3, 4).powf(1.3) * 1.3,
            TerrainShape::Rocky => {
                let v = self.bosses(x, 80.0, s + 5, 0.7, 0.6, 0.0) * 0.95
                    + 0.12 * fbm1(x / 30.0, s + 6, 2);
                let q = v * 6.0;
                let f = q.floor();
                (f + sstep(0.4, 1.0, q - f)) / 6.0 * 0.5 + v * 0.5
            }
            TerrainShape::Spiky => {
                let cx = (x / 5.0).floor() as i32;
                let v = self.bosses(f64::from(cx) * 5.0 + 2.5, 64.0, s + 7, 0.55, 2.2, 0.3);
                let jag = (hash2(cx, 3, s) - 0.5) * 0.13
                    + 0.07 * (vn1(f64::from(cx) / 3.3, s + 12) - 0.5);
                0.12 + 0.2 * fbm1(x / 36.0, s + 8, 3) + v * 1.2 + jag * (0.3 + v * 3.0).min(1.0)
            }
            TerrainShape::Terrace => {
                let q = fbm1(x / 90.0, s + 9, 3) * 4.0;
                let f = q.floor();
                let fr = q - f;
                (f + sstep(0.72, 1.0, fr)) / 4.0 * 1.2
                    + 0.22 * fbm1(x / 16.0, s + 13, 2)
                    + 0.12 * ridge1(x / 9.0, s + 15, 4)
            }
            TerrainShape::Slope => {
                let sv = 0.5 + 0.5 * (x / 150.0 + f64::from(s)).sin();
                sv * sv * 1.1 + fbm1(x / 40.0, s + 11, 3) * 0.25
            }
        }
    }

    pub fn form_at(&self, x: f64) -> f64 {
        const CW: f64 = 420.0;
        let c = (x / CW).floor() as i32;
        let mut r = Rng::new(self.seed ^ (c as u32).wrapping_mul(0x2545_F491));
        let f_idx = (r.next() * FORMS.len() as f64) as usize;
        let ft = FORMS[f_idx.min(FORMS.len() - 1)];
        let cx = (f64::from(c) + 0.3 + r.next() * 0.4) * CW;
        let hf = self.h as f64;
        let dx = x - cx;
        let w = r.r(70.0, 150.0);
        let h = r.r(0.06, 0.14) * hf;
        let cu = c as u32;
        let v = match ft {
            FormKind::Mesa => {
                let e = r.r(8.0, 18.0);
                let hw = w * 0.5;
                let tilt = (r.next() - 0.5) * 0.4;
                let crag = if r.next() < 0.5 { -1.0 } else { 1.0 };
                let top = 0.74
                    + 0.3 * fbm1(x / 28.0, cu.wrapping_add(7), 3)
                    + 0.16 * ridge1(x / 11.0, cu.wrapping_add(9), 4)
                    + tilt * dx / hw
                    + 0.22 * (1.0 - (dx - crag * hw * 0.55).abs() / (hw * 0.3)).max(0.0);
                h * top * sstep(-hw - e, -hw, dx) * (1.0 - sstep(hw, hw + e, dx))
            }
            FormKind::Spire => {
                let hw = w * 0.3;
                let u = (dx - (vn1(x / 40.0, cu.wrapping_add(4)) - 0.5) * 8.0).abs() / hw;
                if u >= 1.0 {
                    0.0
                } else {
                    let q = (1.0 - u.powf(2.6)).powf(0.6);
                    let st = q * 5.0;
                    let f = st.floor();
                    let stepped = (f + sstep(0.5, 1.0, st - f)) / 5.0;
                    let pkx = (r.next() - 0.5) * 0.7;
                    let uc = (dx / hw - pkx) * 1.4;
                    let crown = (1.0 - uc * uc).max(0.0);
                    let body = lerp(stepped * 0.75 + q * 0.25, q, sstep(0.55, 0.85, q));
                    h * 1.5
                        * (body * 0.82
                            + 0.18 * crown * q
                            + 0.05 * ridge1(x / 7.0, cu.wrapping_add(6), 4) * q)
                        * (0.92 + 0.12 * vn1(x / 9.0, cu.wrapping_add(3)))
                }
            }
            FormKind::Twin => {
                let u1 = (dx + w * 0.28).abs() / (w * 0.34);
                let u2 = (dx - w * 0.3).abs() / (w * 0.28);
                let a = if u1 < 1.0 {
                    (1.0 - u1 * u1 * u1).powf(0.6)
                } else {
                    0.0
                };
                let b = if u2 < 1.0 {
                    (1.0 - u2 * u2 * u2).powf(0.6)
                } else {
                    0.0
                };
                h * 1.1
                    * a.max(0.8 * b).max(0.35 * (a + b))
                    * (0.92 + 0.12 * vn1(x / 11.0, cu.wrapping_add(5)))
            }
            FormKind::Hills => {
                let q = if dx.abs() < w {
                    (dx / w * FRAC_PI_2).cos()
                } else {
                    0.0
                };
                h * 0.6 * q * q
            }
            FormKind::Basin => {
                let q = if dx.abs() < w {
                    (dx / w * FRAC_PI_2).cos()
                } else {
                    0.0
                };
                -h * 0.5 * q * q
            }
            FormKind::None => 0.0,
        };
        if v == 0.0 {
            return 0.0;
        }
        let (a, b, t) = self.biome_at(x);
        let k =
            self.biomes[a].forms[ft as usize] * (1.0 - t) + self.biomes[b].forms[ft as usize] * t;
        v * k
    }

    pub fn form_at_cached(&mut self, x: f64) -> f64 {
        let xi = x.floor() as i32;
        let slot = (xi as usize) & 8191;
        if self.f_key[slot] == xi {
            return f64::from(self.f_cache[slot]);
        }
        let v = self.form_at(f64::from(xi));
        self.f_key[slot] = xi;
        self.f_cache[slot] = v as f32;
        v
    }

    pub fn ground_y(&mut self, x: f64) -> i32 {
        let xi = x.round() as i32;
        let k = (xi as usize) & 8191;
        if self.g_key[k] == xi {
            return i32::from(self.g_cache[k]);
        }
        let xf = f64::from(xi);
        let (a, b, t) = self.biome_at(xf);
        let hf = self.h as f64;
        let amp = 0.55 + 0.9 * self.energy_at(xf);
        let eval_f = |bi: usize| {
            let bm = &self.biomes[bi];
            hf * (bm.base + bm.drop) - hf * bm.amp * amp * self.shape_of(bi, xf)
        };
        let base_y = if a == b {
            eval_f(a)
        } else {
            lerp(eval_f(a), eval_f(b), t)
        };
        let y = (base_y - self.form_at(xf)).round() as i32;
        self.g_key[k] = xi;
        self.g_cache[k] = y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        y
    }

    #[inline]
    pub fn cover_at(&self, x: f64) -> f64 {
        sstep(0.15, 0.85, self.weight_of(x, BiomeId::Cave.index()))
    }

    pub fn ceil_y(&mut self, x: f64) -> i32 {
        let xi = x.round() as i32;
        let k = (xi as usize) & 8191;
        if self.c_key[k] == xi {
            return i32::from(self.c_cache[k]);
        }
        let xf = f64::from(xi);
        let c = self.cover_at(xf);
        let sd = (self.seed % 991) + 50;
        let hf = self.h as f64;
        let prof = hf * (0.05 + 0.2 * fbm1(xf / 46.0, sd, 4))
            + 7.0 * ridge1(xf / 13.0, sd + 3, 4)
            + 3.0 * vn1(xf / 3.5, sd + 4)
            + 6.0;
        let y = if c <= 0.001 {
            -1
        } else {
            (prof - (1.0 - c) * (hf * 0.27 + 16.0)).round() as i32
        };
        self.c_key[k] = xi;
        self.c_cache[k] = y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        y
    }

    // ------------------------------------------------------------------ music input
    #[allow(dead_code)]
    pub fn beat(&mut self, ev_type: u8, s: f64) {
        self.pending.push((ev_type, s));
    }

    // ------------------------------------------------------------------ generation
    pub fn generate(&mut self, initial: bool) {
        let front = self.frontier();
        while let Some(last) = self.segs.last().copied() {
            if front > last.start + last.len {
                self.new_segment(last.start + last.len);
            } else {
                break;
            }
        }
        while self.gen_x < front {
            let gx = self.gen_x;
            self.gen_chunk(gx, initial);
            self.gen_x += 32.0;
        }
        while self.back_gen < self.cam_x * 0.7 + self.w as f64 + 80.0 {
            let lx = self.back_gen;
            self.gen_back(lx);
            self.back_gen += 30.0;
        }
        while self.mid_gen < self.cam_x * 0.4 + self.w as f64 + 140.0 {
            let lx = self.mid_gen;
            self.gen_mid(lx);
            self.mid_gen += 55.0;
        }
        while self.fg_gen < self.cam_x * 1.35 + self.w as f64 + 100.0 {
            let lx = self.fg_gen;
            self.gen_fg(lx);
            self.fg_gen += 90.0;
        }
    }

    pub fn add_obj(&mut self, mut o: WorldObj) {
        o.armed = o.trig >= 0;
        if !o.armed {
            o.g = 1.0;
        }
        o.t0 = -9.0;
        self.objs.push(o);
    }

    pub fn gen_chunk(&mut self, x0: f64, _initial: bool) {
        let ci = (x0 / 32.0).floor() as i32;
        self.energy_cells
            .insert(ci, clamp(self.levels.energy, 0.0, 1.0));
        if self.energy_cells.len() > 400 {
            self.energy_cells.retain(|&k, _| k >= ci - 300);
        }
        let mut r = Rng::new(self.seed ^ (ci as u32).wrapping_mul(0x9E37_79B1));
        let e = self.levels.energy;
        let n = 2 + usize::from(r.next() < 0.45 + e * 0.4) + usize::from(r.next() < 0.35);
        for _ in 0..n {
            let x = x0 + r.next() * 32.0;
            let (a, b, t) = self.biome_at(x);
            let bi = if r.next() < t { b } else { a };
            self.spawn_main(&mut r, x.round(), bi);
        }
        // One landmark per stretch of biome, a little after the blend.
        let mut seg_idx = None;
        for (idx, sg) in self.segs.iter().enumerate() {
            if sg.start <= x0 {
                seg_idx = Some(idx);
            }
        }
        if let Some(idx) = seg_idx {
            let sg = self.segs[idx];
            if !sg.lm
                && x0 >= sg.start + TW * 0.8
                && (sg.start > -1e8 || x0 > self.cam_x + self.w as f64 * 0.5)
            {
                self.segs[idx].lm = true;
                self.spawn_landmark(&mut r, (x0 + 16.0).round(), sg.b);
            }
        }
        // Ceiling growth in caves.
        if self.cover_at(x0 + 16.0) > 0.35 {
            for _ in 0..2 {
                let x = (x0 + r.next() * 32.0).round();
                self.spawn_ceil(&mut r, x);
            }
        }
    }

    pub fn gen_back(&mut self, lx: f64) {
        let mut r = Rng::new(self.seed ^ (lx.floor() as i32 as u32).wrapping_mul(0x85EB_CA6B));
        let main_x = self.cam_x + (lx - self.cam_x * 0.7);
        let (a, b, t) = self.biome_at(main_x.min(self.frontier() - 1.0));
        let bi = if r.next() < t { b } else { a };
        self.spawn_back(&mut r, lx, bi);
    }

    pub fn gen_mid(&mut self, lx: f64) {
        let mut r = Rng::new(self.seed ^ (lx.floor() as i32 as u32).wrapping_mul(0xC2B2_AE35));
        let main_x = self.cam_x + (lx - self.cam_x * 0.4);
        let (a, b, t) = self.biome_at(main_x.min(self.frontier() - 1.0));
        let bi = if r.next() < t { b } else { a };
        self.spawn_mid(&mut r, lx, bi);
    }

    pub fn gen_fg(&mut self, lx: f64) {
        let mut r = Rng::new(self.seed ^ (lx.floor() as i32 as u32).wrapping_mul(0x27d4_eb2f));
        if r.next() > 0.42 {
            return;
        }
        let main_x = self.cam_x + (lx - self.cam_x * 1.35);
        let (a, b, t) = self.biome_at(main_x.min(self.frontier() - 1.0));
        let bi = if r.next() < t { b } else { a };
        self.spawn_fg(&mut r, lx, bi);
    }

    // ------------------------------------------------------------------ frame step
    pub fn step_sim(&mut self, dt_raw: f64, tod_w: TodWeights) {
        if self.w == 0 || self.h == 0 {
            return;
        }
        let dt = dt_raw.min(0.1);
        self.time += dt;
        self.wall += dt;
        let l = self.levels;
        self.e_s = lerp(self.e_s, l.energy, 1.0 - (-dt * 1.2).exp());
        self.bass_s = lerp(self.bass_s, l.bass, 1.0 - (-dt * 8.0).exp());

        self.kick *= (-dt * 7.0).exp();
        self.snare *= (-dt * 8.0).exp();
        self.hat *= (-dt * 12.0).exp();
        self.acc *= (-dt * 2.5).exp();

        let pending = std::mem::take(&mut self.pending);
        for (ty, s) in pending {
            self.on_event(ty, s);
        }

        let target = 13.0 * self.speed_mul * (0.55 + 0.9 * self.e_s);
        self.cam_v = lerp(self.cam_v, target, 1.0 - (-dt * 0.8).exp());
        let dx = (self.cam_v + self.kick * 6.0 * self.speed_mul) * dt;
        self.cam_x += dx;

        self.generate(false);
        self.tod = tod_mix(tod_w);
        self.update_objects(dt);
        self.update_life(dt, dx);
    }

    pub fn step_frame(&mut self, dt_raw: f64, tod_w: TodWeights) -> CpuSurface {
        if self.w == 0 || self.h == 0 {
            return CpuSurface {
                width: 0,
                height: 0,
                rgba: Vec::new(),
            };
        }
        self.step_sim(dt_raw, tod_w);
        self.render_to_surface()
    }

    pub fn on_event(&mut self, ty: u8, s: f64) {
        if ty == EV_KICK {
            self.kick = self.kick.max(s);
            self.waves.push(self.time);
            if self.waves.len() > 4 {
                self.waves.remove(0);
            }
        } else if ty == EV_SNARE {
            self.snare = self.snare.max(s);
            for sc in &mut self.schools {
                if sc.n >= 3 {
                    sc.dart = 1.0;
                    sc.glint = self.time;
                }
            }
            for sp in &mut self.specials {
                if sp.k == SpecialKind::Jelly {
                    sp.squeeze = 1.0;
                }
            }
        } else if ty == EV_HAT {
            self.hat = self.hat.max(s);
            if self.sim_rng.next() < 0.35 * s {
                let x = self.sim_rng.next() * self.w as f64;
                let y = f64::from(self.y_surf) + 12.0 + self.sim_rng.next() * (self.h as f64 * 0.7);
                let max = 0.35 + self.sim_rng.next() * 0.2;
                self.parts.push(Particle {
                    k: PartKind::Twk,
                    x,
                    y,
                    vx: 0.0,
                    vy: 0.0,
                    life: 0.0,
                    max,
                    r: 1,
                    ph: 0.0,
                    c: 0,
                    hot: false,
                    hue: 0,
                });
            }
        } else if ty == EV_ACCENT {
            self.acc = 1.0;
            self.bio_wave = self.time;
            let front = self.frontier();
            if let Some(last) = self.segs.last()
                && self.fixed_biome < 0
                && front - last.start > 650.0
                && Rng::new(self.seed.wrapping_add((self.time * 10.0).floor() as u32)).next() < 0.6
            {
                self.new_segment(front + 4.0);
            }
            for sc in &mut self.schools {
                sc.burst = 1.0;
            }
            self.accent_life();
        }

        // Grow objects waiting just ahead, in step with the music.
        let want = match ty {
            EV_KICK => 2,
            EV_SNARE => 3,
            EV_HAT => 4,
            _ => 6,
        };
        let lo = self.cam_x + self.w as f64 * 0.42;
        let hi = self.cam_x + self.w as f64 + 24.0;
        let mut grow_indices = Vec::new();
        for (idx, o) in self.objs.iter().enumerate() {
            if !o.armed || o.x < lo || o.x > hi {
                continue;
            }
            if o.trig != ty as i8 && ty != EV_ACCENT {
                continue;
            }
            grow_indices.push(idx);
            if grow_indices.len() >= want {
                break;
            }
        }
        for idx in grow_indices {
            self.start_grow(idx);
        }

        // Standing objects react to the beat.
        let left_bound = self.cam_x - 40.0;
        let right_bound = self.cam_x + self.w as f64 + 40.0;
        let mut vent_spawns = Vec::new();
        for o in &mut self.objs {
            if o.react == ReactKind::None || o.x <= left_bound || o.x >= right_bound {
                continue;
            }
            match o.react {
                ReactKind::Open => {
                    if ty == EV_ACCENT || (ty == EV_KICK && self.sim_rng.next() < 0.12) {
                        o.open_t = Some(self.time);
                    }
                }
                ReactKind::Retract => {
                    if ty == EV_KICK {
                        o.ret = o.ret.max(0.6 + s * 0.4);
                    }
                }
                ReactKind::Pop => {
                    if ty == EV_SNARE {
                        o.pop = 1.0;
                    }
                    if ty == EV_KICK {
                        o.pop = o.pop.max(0.4);
                    }
                }
                ReactKind::Pulse => {
                    if ty == EV_KICK || ty == EV_ACCENT {
                        o.pulse = 1.0;
                    } else if ty == EV_HAT {
                        o.pulse = o.pulse.max(0.4);
                    }
                }
                ReactKind::Tilt => {
                    if ty == EV_KICK {
                        o.tilt = 1.0;
                    }
                }
                ReactKind::Vent => {
                    if ty == EV_KICK || ty == EV_ACCENT {
                        let n = if ty == EV_ACCENT { 10 } else { 4 };
                        vent_spawns.push((o.x, o.top_y.unwrap_or(200.0), n));
                    }
                }
                ReactKind::Stone => {
                    if ty == EV_KICK || ty == EV_SNARE || ty == EV_ACCENT {
                        o.burst = if ty == EV_KICK { 0.7 } else { 1.0 };
                    }
                }
                ReactKind::None => {}
            }
        }
        for (ox, top_y, n) in vent_spawns {
            for _ in 0..n {
                let px = ox - self.cam_x + (self.sim_rng.next() - 0.5) * 3.0;
                let vx = (self.sim_rng.next() - 0.5) * 4.0;
                let vy = -14.0 - self.sim_rng.next() * 16.0;
                let r = if self.sim_rng.next() < 0.4 { 2 } else { 1 };
                let ph = self.sim_rng.next() * 6.0;
                self.parts.push(Particle {
                    k: PartKind::Bub,
                    x: px,
                    y: top_y,
                    vx,
                    vy,
                    life: 0.0,
                    max: 9.0,
                    r,
                    ph,
                    c: 0,
                    hot: true,
                    hue: 0,
                });
            }
        }

        // Pufferfish inflate on accent.
        if ty == EV_ACCENT {
            for sc in &mut self.schools {
                if sc.sp.puff {
                    for m in &mut sc.members {
                        if self.sim_rng.next() < 0.8 {
                            m.puff_t = self.time;
                        }
                    }
                }
            }
        }
    }

    pub fn start_grow(&mut self, idx: usize) {
        if idx >= self.objs.len() {
            return;
        }
        let (ox, is_ceil, big, ow, bi) = {
            let o = &mut self.objs[idx];
            o.armed = false;
            o.t0 = self.time;
            (o.x, o.is_ceil, o.big, o.w.max(8) as f64, o.bi)
        };
        if is_ceil {
            return;
        }
        let sx = ox - self.cam_x;
        let gy = f64::from(self.ground_y(ox));
        let top_c = self.biomes[bi]
            .top
            .first()
            .copied()
            .unwrap_or(pk(200, 180, 140));
        let n = if big { 14 } else { 6 };
        for _ in 0..n {
            let px = sx + (self.sim_rng.next() - 0.5) * ow;
            let vx = (self.sim_rng.next() - 0.5) * 14.0;
            let vy = -self.sim_rng.next() * 10.0 - 3.0;
            let max = 0.9 + self.sim_rng.next() * 0.6;
            self.parts.push(Particle {
                k: PartKind::Puff,
                x: px,
                y: gy - 1.0,
                vx,
                vy,
                life: 0.0,
                max,
                r: 1,
                ph: 0.0,
                c: top_c,
                hot: false,
                hue: 0,
            });
        }
        if big {
            for _ in 0..5 {
                let px = sx + (self.sim_rng.next() - 0.5) * 8.0;
                let vy = -12.0 - self.sim_rng.next() * 10.0;
                let r = if self.sim_rng.next() < 0.3 { 2 } else { 1 };
                let ph = self.sim_rng.next() * 6.0;
                self.parts.push(Particle {
                    k: PartKind::Bub,
                    x: px,
                    y: gy - 4.0,
                    vx: 0.0,
                    vy,
                    life: 0.0,
                    max: 6.0,
                    r,
                    ph,
                    c: 0,
                    hot: false,
                    hue: 0,
                });
            }
        }
    }

    pub fn update_objects(&mut self, _dt: f64) {
        let cut = self.cam_x - 120.0;
        let auto = self.cam_x + self.w as f64 * 0.36;
        let mut auto_grow = Vec::new();
        for (idx, o) in self.objs.iter().enumerate() {
            if o.armed && o.x < auto {
                auto_grow.push(idx);
            }
        }
        for idx in auto_grow {
            self.start_grow(idx);
        }
        for o in &mut self.objs {
            if o.t0 > -9.0 {
                let t = self.time - o.t0;
                o.g = if t < 0.0 {
                    0.0
                } else {
                    1.0 - (-7.0 * t).exp() * (9.0 * t).cos()
                };
                if t > 1.5 {
                    o.g = 1.0;
                    o.t0 = -9.0;
                }
            }
        }
        if self.objs.first().is_some_and(|o| o.x < cut) {
            self.objs.retain(|o| o.x + o.w as f64 > cut);
        }
        let bc = self.cam_x * 0.7 - 150.0;
        if self.back.first().is_some_and(|o| o.x < bc) {
            self.back.retain(|o| o.x + o.w as f64 > bc);
        }
        let mc = self.cam_x * 0.4 - 220.0;
        if self.mid.first().is_some_and(|o| o.x < mc) {
            self.mid.retain(|o| o.x + o.w as f64 > mc);
        }
        let fc = self.cam_x * 1.35 - 200.0;
        if self.fg.first().is_some_and(|o| o.x < fc) {
            self.fg.retain(|o| o.x + o.w as f64 > fc);
        }
    }
}
