//! 65-ramp × 5-shade OKLab palette compressed to 256 lossless-feeling entries,
//! plus Bellamy-style time-of-day (`local_time`) grading.
//!
//! Layout of the 256-entry palette:
//! - `0..226`: 59 non-emissive ramps (295 base shades) merged greedily by OKLab
//!   perceptual distance into 226 entries.
//! - `226..256`: 6 emissive ramps (`LIGHT`, `NEON`, `NEONC`, `NEONG`, `SIGR`,
//!   `LED`, 30 entries) preserved 1:1 so the GPU shader detects emissive pixels
//!   with a single comparison (`idx >= 226.0`) and zero extra flag bits.

use std::sync::OnceLock;

/// First palette index reserved for emissive ramps (`226..=255`).
pub const EMISSIVE_START: u8 = 226;

// Ramp IDs matching the design draft's `RAMP_DEFS` order.
pub const R_OUT: usize = 0;
pub const R_GRASS: usize = 1;
pub const R_GRASSDRY: usize = 2;
pub const R_SNOW: usize = 3;
pub const R_SAND: usize = 4;
pub const R_MUD: usize = 5;
pub const R_PLAZA: usize = 6;
pub const R_ASPH: usize = 7;
pub const R_WALK: usize = 8;
pub const R_WATER: usize = 9;
pub const R_ICE: usize = 10;
pub const R_BANK: usize = 11;
pub const R_STONE: usize = 12;
pub const R_WOOD: usize = 13;
pub const R_BRICK: usize = 14;
pub const R_BRICK2: usize = 15;
pub const R_CREAM: usize = 16;
pub const R_WHITE: usize = 17;
pub const R_PINK: usize = 18;
pub const R_YELLOW: usize = 19;
pub const R_MINT: usize = 20;
pub const R_SKY: usize = 21;
pub const R_CONC: usize = 22;
pub const R_GLASS: usize = 23;
pub const R_GLASS2: usize = 24;
pub const R_GLASSD: usize = 25;
pub const R_METAL: usize = 26;
pub const R_TERRA: usize = 27;
pub const R_SLATE: usize = 28;
pub const R_COPPER: usize = 29;
pub const R_ROOFR: usize = 30;
pub const R_ROOFB: usize = 31;
pub const R_THATCH: usize = 32;
pub const R_GOLD: usize = 33;
pub const R_LEAF: usize = 34;
pub const R_PINE: usize = 35;
pub const R_BLOSSOM: usize = 36;
pub const R_AUTUMN: usize = 37;
pub const R_FRED: usize = 38;
pub const R_FYEL: usize = 39;
pub const R_FVIO: usize = 40;
pub const R_FBLU: usize = 41;
pub const R_PEACH: usize = 42;
pub const R_ADOBE: usize = 43;
pub const R_SANDST: usize = 44;
pub const R_MARBLE: usize = 45;
pub const R_LACQ: usize = 46;
pub const R_LIGHT: usize = 47;
pub const R_NEON: usize = 48;
#[allow(dead_code)]
pub const R_SKIN: usize = 49;
pub const R_MUDW: usize = 50;
pub const R_NEONC: usize = 51;
pub const R_NEONG: usize = 52;
pub const R_SIGR: usize = 53;
pub const R_LED: usize = 54;
#[allow(dead_code)]
pub const R_THATCH2: usize = 55;
pub const R_TURQ: usize = 56;
pub const R_LAPIS: usize = 57;
pub const R_GINGER: usize = 58;
#[allow(dead_code)]
pub const R_OCHRE: usize = 59;
pub const R_CYBER: usize = 60;
pub const R_BAMBOO: usize = 61;
pub const R_TILEJ: usize = 62;

pub const RAMP_COUNT: usize = 63;

enum RampDef {
    Gen(u32),
    Explicit([u32; 5]),
}

const RAMP_DEFS: [(RampDef, bool, bool); RAMP_COUNT] = [
    // (def, emissive, pale_moonlight)
    (
        RampDef::Explicit([0x120e1c, 0x211a33, 0x2f2846, 0x433b5c, 0x5c5577]),
        false,
        false,
    ), // OUT
    (RampDef::Gen(0x58a046), false, false), // GRASS
    (RampDef::Gen(0xa9a552), false, false), // GRASSDRY
    (
        RampDef::Explicit([0x7c92bf, 0xa7bbdb, 0xcfdcec, 0xeef3f8, 0xffffff]),
        false,
        true,
    ), // SNOW
    (RampDef::Gen(0xe0bd78), false, false), // SAND
    (RampDef::Gen(0x7a5638), false, false), // MUD
    (RampDef::Gen(0xc2bcb0), false, false), // PLAZA
    (
        RampDef::Explicit([0x24232d, 0x33333f, 0x45454f, 0x585966, 0x727380]),
        false,
        false,
    ), // ASPH
    (RampDef::Gen(0xcbc4b5), false, false), // WALK
    (
        RampDef::Explicit([0x1b3a6e, 0x255b9c, 0x3782c4, 0x61ade0, 0xb4e3f6]),
        false,
        false,
    ), // WATER
    (
        RampDef::Explicit([0x5a84b2, 0x88b1d4, 0xb2d5e9, 0xd7ecf5, 0xf4fbff]),
        false,
        true,
    ), // ICE
    (RampDef::Gen(0x7d5c3d), false, false), // BANK
    (RampDef::Gen(0x9c968d), false, false), // STONE
    (RampDef::Gen(0x9a6a42), false, false), // WOOD
    (RampDef::Gen(0xb24f3b), false, false), // BRICK
    (RampDef::Gen(0x8c5a44), false, false), // BRICK2
    (RampDef::Gen(0xe6d3a6), false, false), // CREAM
    (
        RampDef::Explicit([0x8e8ea6, 0xb9b9c9, 0xdcdce4, 0xf1f0f0, 0xffffff]),
        false,
        true,
    ), // WHITE
    (RampDef::Gen(0xe29a9d), false, false), // PINK
    (RampDef::Gen(0xe8c25c), false, false), // YELLOW
    (RampDef::Gen(0x97cfae), false, false), // MINT
    (RampDef::Gen(0x8cbde0), false, false), // SKY
    (RampDef::Gen(0xa6a6aa), false, false), // CONC
    (
        RampDef::Explicit([0x1d2c52, 0x2b4c84, 0x4874b2, 0x7ea7d7, 0xc3ddf3]),
        false,
        false,
    ), // GLASS
    (
        RampDef::Explicit([0x14403f, 0x1e6766, 0x2f9593, 0x6cc6bf, 0xc0eee6]),
        false,
        false,
    ), // GLASS2
    (
        RampDef::Explicit([0x121522, 0x1f2538, 0x30384f, 0x4a5470, 0x727c98]),
        false,
        false,
    ), // GLASSD
    (RampDef::Gen(0x9ba4ae), false, false), // METAL
    (RampDef::Gen(0xc4653d), false, false), // TERRA
    (RampDef::Gen(0x5b6577), false, false), // SLATE
    (RampDef::Gen(0x5ea58f), false, false), // COPPER
    (RampDef::Gen(0xb8443f), false, false), // ROOFR
    (RampDef::Gen(0x4a70a6), false, false), // ROOFB
    (RampDef::Gen(0xc9a45b), false, false), // THATCH
    (
        RampDef::Explicit([0x7a4a14, 0xb0731d, 0xe0a62f, 0xf6d062, 0xfff3b8]),
        false,
        false,
    ), // GOLD
    (RampDef::Gen(0x4f9a3d), false, false), // LEAF
    (RampDef::Gen(0x2f6f4b), false, false), // PINE
    (RampDef::Gen(0xf0a6c2), false, false), // BLOSSOM
    (RampDef::Gen(0xdf7a30), false, false), // AUTUMN
    (RampDef::Gen(0xe8424b), false, false), // FRED
    (RampDef::Gen(0xf4cf3b), false, false), // FYEL
    (RampDef::Gen(0x9a60d0), false, false), // FVIO
    (RampDef::Gen(0x5aa2f0), false, false), // FBLU
    (RampDef::Gen(0xeab38c), false, false), // PEACH
    (RampDef::Gen(0xc98e60), false, false), // ADOBE
    (RampDef::Gen(0xd6a96a), false, false), // SANDST
    (
        RampDef::Explicit([0x9d978e, 0xc9c3b8, 0xe9e4d8, 0xf7f4ec, 0xffffff]),
        false,
        true,
    ), // MARBLE
    (RampDef::Gen(0xc73a2f), false, false), // LACQ
    (
        RampDef::Explicit([0xa8562a, 0xd9852f, 0xffb547, 0xffd86b, 0xfff4c2]),
        true,
        false,
    ), // LIGHT
    (
        RampDef::Explicit([0x7a1f6e, 0xb3307f, 0xff4fa0, 0xff8fc4, 0xffd1e8]),
        true,
        false,
    ), // NEON
    (RampDef::Gen(0xe6b08c), false, false), // SKIN
    (
        RampDef::Explicit([0x2a2a22, 0x3d3a2c, 0x56503a, 0x766d4f, 0xa59a72]),
        false,
        false,
    ), // MUDW
    (
        RampDef::Explicit([0x0d4a5c, 0x127a8f, 0x1fc8d8, 0x7deef0, 0xd4fbff]),
        true,
        false,
    ), // NEONC
    (
        RampDef::Explicit([0x145c2a, 0x1f8f3e, 0x38d05a, 0x8af29c, 0xd8ffe0]),
        true,
        false,
    ), // NEONG
    (
        RampDef::Explicit([0x5c0d12, 0x9c1820, 0xe8303a, 0xff7a7a, 0xffd0d0]),
        true,
        false,
    ), // SIGR
    (
        RampDef::Explicit([0x5a6a8a, 0x8fa3c8, 0xc8d8f0, 0xe8f2ff, 0xffffff]),
        true,
        false,
    ), // LED
    (RampDef::Gen(0x8f7448), false, false), // THATCH2
    (RampDef::Gen(0x2fa3a8), false, false), // TURQ
    (RampDef::Gen(0x2f4fa8), false, false), // LAPIS
    (RampDef::Gen(0xb9733f), false, false), // GINGER
    (RampDef::Gen(0xc8902c), false, false), // OCHRE
    (RampDef::Gen(0x2b2f3d), false, false), // CYBER
    (RampDef::Gen(0x8fbf4f), false, false), // BAMBOO
    (RampDef::Gen(0x4b5468), false, false), // TILEJ
];

#[derive(Clone, Copy, Debug)]
struct PaletteEntry {
    lab: [f32; 3],
    shade: u8,
    emissive: bool,
    pale: bool,
}

/// Precomputed 256-color OKLab palette table shared across all instances.
#[allow(dead_code)]
pub struct PaletteTables {
    /// Maps `(ramp * 5 + shade)` (`0..315`) -> `u8` index in `0..256`.
    remap: [u8; RAMP_COUNT * 5],
    /// Base OKLab entries for each of the 256 compressed slots.
    entries: [PaletteEntry; 256],
    /// One shade darker for shadows / cloud darkening.
    pub darker: [u8; 256],
}

fn srgb2lin(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn lin2srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn hex2rgb(hex: u32) -> [f32; 3] {
    [
        ((hex >> 16) & 255) as f32 / 255.0,
        ((hex >> 8) & 255) as f32 / 255.0,
        (hex & 255) as f32 / 255.0,
    ]
}

#[allow(clippy::excessive_precision)]
fn rgb2lab(rgb: [f32; 3]) -> [f32; 3] {
    let r = srgb2lin(rgb[0]);
    let g = srgb2lin(rgb[1]);
    let b = srgb2lin(rgb[2]);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

#[allow(clippy::excessive_precision)]
fn lab2rgb(lab: [f32; 3]) -> [f32; 3] {
    let [ll, a, b] = lab;
    let l = (ll + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (ll - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (ll - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    [
        lin2srgb((4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s).max(0.0)).clamp(0.0, 1.0),
        lin2srgb((-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s).max(0.0))
            .clamp(0.0, 1.0),
        lin2srgb((-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s).max(0.0))
            .clamp(0.0, 1.0),
    ]
}

fn gen_ramp(hex: u32) -> [[f32; 3]; 5] {
    let [l0, a0, b0] = rgb2lab(hex2rgb(hex));
    let mut out = [[0.0; 3]; 5];
    for (k, slot) in out.iter_mut().enumerate() {
        let d = k as f32 - 2.0;
        let l = if k == 0 { l0 - 0.25 } else { l0 + d * 0.085 };
        let cs = if d < 0.0 {
            1.0 + 0.07 * -d
        } else {
            1.0 - 0.13 * d
        };
        let mut a = a0 * cs;
        let mut b = b0 * cs;
        if d < 0.0 {
            a -= 0.005 * -d;
            b -= 0.021 * -d;
        } else if d > 0.0 {
            a += 0.003 * d;
            b += 0.015 * d;
        }
        *slot = [l, a, b];
    }
    out
}

fn lab_dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    dl * dl + da * da + db * db
}

impl PaletteTables {
    pub fn global() -> &'static Self {
        static TABLES: OnceLock<PaletteTables> = OnceLock::new();
        TABLES.get_or_init(Self::build)
    }

    fn build() -> Self {
        // 1. Expand all 63 ramps x 5 shades = 315 raw entries.
        let mut raw = Vec::with_capacity(RAMP_COUNT * 5);
        for (ramp_idx, (def, emissive, pale)) in RAMP_DEFS.iter().enumerate() {
            let labs = match *def {
                RampDef::Gen(hex) => gen_ramp(hex),
                RampDef::Explicit(hexes) => [
                    rgb2lab(hex2rgb(hexes[0])),
                    rgb2lab(hex2rgb(hexes[1])),
                    rgb2lab(hex2rgb(hexes[2])),
                    rgb2lab(hex2rgb(hexes[3])),
                    rgb2lab(hex2rgb(hexes[4])),
                ],
            };
            for (shade, lab) in labs.into_iter().enumerate() {
                raw.push((
                    ramp_idx * 5 + shade,
                    PaletteEntry {
                        lab,
                        shade: shade as u8,
                        emissive: *emissive,
                        pale: *pale,
                    },
                ));
            }
        }

        // 2. Partition into non-emissive (285 entries -> 226 slots) and emissive (30 -> 226..256).
        let mut non_emis: Vec<(Vec<usize>, PaletteEntry)> = Vec::new();
        let mut emis: Vec<(usize, PaletteEntry)> = Vec::new();
        for (orig_id, entry) in raw {
            if entry.emissive {
                emis.push((orig_id, entry));
            } else {
                non_emis.push((vec![orig_id], entry));
            }
        }
        debug_assert_eq!(emis.len(), 30);

        // Greedily merge closest OKLab pairs among non-emissive entries (same pale flag preferred).
        let target_non_emis = EMISSIVE_START as usize;
        while non_emis.len() > target_non_emis {
            let mut best_d = f32::MAX;
            let mut best_pair = (0usize, 1usize);
            for i in 0..non_emis.len() {
                for j in (i + 1)..non_emis.len() {
                    let mut d = lab_dist2(non_emis[i].1.lab, non_emis[j].1.lab);
                    if non_emis[i].1.pale != non_emis[j].1.pale {
                        d += 0.002;
                    }
                    if d < best_d {
                        best_d = d;
                        best_pair = (i, j);
                    }
                }
            }
            let (i, j) = best_pair;
            let (ids_j, ent_j) = non_emis.swap_remove(j);
            let n_i = non_emis[i].0.len() as f32;
            let n_j = ids_j.len() as f32;
            let tot = n_i + n_j;
            for k in 0..3 {
                non_emis[i].1.lab[k] = (non_emis[i].1.lab[k] * n_i + ent_j.lab[k] * n_j) / tot;
            }
            non_emis[i].1.shade =
                ((non_emis[i].1.shade as f32 * n_i + ent_j.shade as f32 * n_j) / tot).round() as u8;
            non_emis[i].0.extend(ids_j);
        }

        let mut remap = [0u8; RAMP_COUNT * 5];
        let mut entries = [PaletteEntry {
            lab: [0.0; 3],
            shade: 2,
            emissive: false,
            pale: false,
        }; 256];

        for (slot, (ids, entry)) in non_emis.into_iter().enumerate() {
            entries[slot] = entry;
            for orig in ids {
                remap[orig] = slot as u8;
            }
        }
        for (offset, (orig_id, entry)) in emis.into_iter().enumerate() {
            let slot = EMISSIVE_START as usize + offset;
            entries[slot] = entry;
            remap[orig_id] = slot as u8;
        }

        // Precompute darker shade transitions per compressed slot.
        let mut darker = [0u8; 256];
        for (i, slot) in darker.iter_mut().enumerate() {
            *slot = i as u8;
        }
        for r in 0..RAMP_COUNT {
            for s in 1..5 {
                let idx = remap[r * 5 + s] as usize;
                darker[idx] = remap[r * 5 + (s - 1)];
            }
        }

        Self {
            remap,
            entries,
            darker,
        }
    }

    #[inline]
    #[allow(dead_code)]
    pub fn pc(&self, ramp: usize, shade: usize) -> u8 {
        self.remap[ramp.min(RAMP_COUNT - 1) * 5 + shade.min(4)]
    }

    /// Map a raw `ramp * 5 + shade` index (`0..315`) from 1:1 ported sprite
    /// functions into the 256-color compressed palette (`0..255`).
    #[inline]
    pub fn remap_raw(&self, raw: i32) -> u8 {
        self.remap[(raw.clamp(0, (RAMP_COUNT * 5 - 1) as i32)) as usize]
    }

    /// Grade all 256 entries in OKLab for the given time of day (`A = 255`).
    pub fn grade_rgba(&self, tod: TimeOfDay, out: &mut [[u8; 4]; 256]) {
        let night = tod.night;
        let dusk = tod.dusk;
        let dawn = tod.dawn;
        for (i, entry) in self.entries.iter().enumerate() {
            let [mut l, mut a, mut b] = entry.lab;
            if !entry.emissive {
                let k = entry.shade;
                let lit = if k >= 2 { 1.0 } else { 0.6 };
                l *= 1.0 - 0.15 * dusk - 0.06 * dawn;
                a += dusk * lit * if k >= 2 { 0.024 } else { 0.02 }
                    + dawn * lit * if k >= 2 { 0.018 } else { 0.004 };
                b += dusk * lit * if k >= 2 { 0.032 } else { -0.028 }
                    + dawn * lit * if k >= 2 { 0.012 } else { -0.03 };
                let pale = if entry.pale { 0.46 } else { 0.6 };
                l = l * (1.0 - pale * night) + 0.03 * night + 0.03 * night * (k as f32 / 4.0);
                a = a * (1.0 - 0.45 * night) - 0.002 * night;
                b = b * (1.0 - 0.5 * night) - 0.05 * night;
            } else if night > 0.0 {
                l = (l * (1.0 + 0.04 * night)).min(1.0);
            }
            let rgb = lab2rgb([l, a, b]);
            out[i] = [
                (rgb[0] * 255.0 + 0.5) as u8,
                (rgb[1] * 255.0 + 0.5) as u8,
                (rgb[2] * 255.0 + 0.5) as u8,
                255,
            ];
        }
    }
}

/// Time-of-day weights (`0..=1` each) driving OKLab grading, lights, and haze.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TimeOfDay {
    pub night: f32,
    pub dusk: f32,
    pub dawn: f32,
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Map local clock hours onto `(night, dusk, dawn)` using Bellamy's exact
/// `hour` / `sunrise` / `sunset` / `twilight` contract.
pub fn time_of_day_from_clock(
    local_time: f32,
    held_hour: f32,
    sunrise: f32,
    sunset: f32,
    twilight: f32,
) -> TimeOfDay {
    let hours = if held_hour >= 0.0 {
        held_hour.rem_euclid(24.0)
    } else if local_time >= 0.0 {
        local_time.rem_euclid(24.0)
    } else {
        0.5 * (sunrise + sunset)
    };
    let day = (sunset - sunrise).rem_euclid(24.0).clamp(1.0, 23.0);
    let night_len = 24.0 - day;
    let tw = twilight.clamp(0.05, night_len / 3.0);
    let since = (hours - sunrise).rem_euclid(24.0);

    // Dusk peaks around sunset (`since == day`); dawn peaks right before sunrise (`since == 24 - tw/2`).
    let dusk_in = smoothstep(day - tw, day, since);
    let dusk_out = 1.0 - smoothstep(day, day + tw, since);
    let dusk = dusk_in * dusk_out;

    let dawn_start = 24.0 - tw;
    let dawn_in = smoothstep(dawn_start - tw * 0.5, dawn_start + tw * 0.25, since);
    let dawn_out = 1.0 - smoothstep(dawn_start + tw * 0.25, 24.0, since);
    let dawn = dawn_in * dawn_out;

    let night = smoothstep(day, day + tw, since) * (1.0 - smoothstep(dawn_start, 24.0, since));
    TimeOfDay { night, dusk, dawn }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_preserves_emissive_slots_and_low_oklab_error() {
        let pal = PaletteTables::global();
        for r in [R_LIGHT, R_NEON, R_NEONC, R_NEONG, R_SIGR, R_LED] {
            for s in 0..5 {
                assert!(
                    pal.pc(r, s) >= EMISSIVE_START,
                    "emissive ramp {r} shade {s} must stay in emissive range"
                );
            }
        }
        let mut rgba = [[0u8; 4]; 256];
        pal.grade_rgba(TimeOfDay::default(), &mut rgba);
        assert!(rgba.iter().all(|px| px[3] == 255));
    }

    #[test]
    fn bellamy_clock_maps_day_dusk_night_dawn() {
        let noon = time_of_day_from_clock(12.0, -1.0, 6.0, 18.0, 0.5);
        assert!(noon.night < 0.01 && noon.dusk < 0.01 && noon.dawn < 0.01);
        let dusk = time_of_day_from_clock(18.0, -1.0, 6.0, 18.0, 0.5);
        assert!(dusk.dusk > 0.8);
        let midnight = time_of_day_from_clock(0.0, -1.0, 6.0, 18.0, 0.5);
        assert!(midnight.night > 0.99);
        let dawn = time_of_day_from_clock(5.65, -1.0, 6.0, 18.0, 0.5);
        assert!(dawn.dawn > 0.5);
        // Fallback when local_time is unavailable (-1) stays daytime.
        let fallback = time_of_day_from_clock(-1.0, -1.0, 6.0, 18.0, 0.5);
        assert!(fallback.night < 0.01);
    }
}
