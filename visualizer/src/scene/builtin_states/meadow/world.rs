//! Verbatim 1:1 Rust port of `world.js` for the Meadow visualizer scene.
//!
//! Covers deterministic PRNG (`Mulberry`), terrain and water carving (`Terrain`),
//! theme palettes and GPU uniform packing (`THEMES`, `THEME_PACK`), species and
//! weighted flora/rock tables, biome zone management (`Zones`), time-of-day
//! lighting (`TOD`, `REALM_TOD`), and weather simulation (`Weather`).

#![allow(dead_code)]

use std::collections::VecDeque;
use std::f32::consts;
use std::sync::LazyLock;

pub const WRAP: f32 = 4096.0;
pub const TAU: f32 = consts::TAU;
pub const LAKE_CELL: f32 = 256.0;
pub const NLAKE: usize = 16;
pub const STRM_N: usize = 256;
pub const STRM_STEP: f32 = 16.0;
pub const POOL_H: f32 = -6.0;
pub const ZONE_HALF: f32 = 35.0;
pub const ZONE_FADE_MS: f64 = 7500.0;
pub const NSLOT: usize = 28;
pub const NUM_THEMES: usize = 9;
pub const SHRUB_SHARE: f32 = 0.32;
pub const SHRUB_LONE: f32 = 0.06;

pub const THEME_NAMES: [&str; NUM_THEMES] = [
    "Spring",
    "Summer",
    "Autumn",
    "Winter",
    "Hell",
    "Otherworld",
    "Desert",
    "Heaven",
    "Dark",
];

pub const TOD_NAMES: [&str; 4] = ["Morning", "Noon", "Sunset", "Night"];

pub const WEATHER_NAMES: [&str; 18] = [
    "Auto",
    "Clear",
    "Cloudy",
    "Overcast",
    "Drizzle",
    "Rain",
    "Downpour",
    "Sunshower",
    "Storm",
    "Thunderstorm",
    "Light Snow",
    "Snow",
    "Blizzard",
    "Fog",
    "Mist",
    "Sandstorm",
    "Ashfall",
    "Rainbow",
];

/// Deterministic Mulberry32 PRNG matching JS `Math.imul` / `>>>` semantics verbatim.
#[derive(Clone, Debug)]
pub struct Mulberry {
    state: u32,
}

impl Mulberry {
    #[inline]
    pub const fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        self.state = self.state.wrapping_add(0x6D2B_79F5);
        let mut t = (self.state ^ (self.state >> 15)).wrapping_mul(1 | self.state);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        t ^ (t >> 14)
    }

    #[inline]
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u32() as f64) / 4_294_967_296.0
    }

    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        self.next_f64() as f32
    }
}

#[inline]
pub const fn mulberry(seed: u32) -> Mulberry {
    Mulberry::new(seed)
}

#[inline]
pub fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn smooth_f64(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

#[inline]
pub fn wmod(z: f32) -> f32 {
    ((z % WRAP) + WRAP) % WRAP
}

#[inline]
pub fn path_x(z: f32) -> f32 {
    22.0 * (z * (TAU / 1024.0)).sin()
        + 8.0 * (z * (TAU / 256.0) + 1.3).sin()
        + 3.0 * (z * (TAU / 128.0) + 0.4).sin()
}

#[inline]
pub fn stream_x(z: f32) -> f32 {
    path_x(z) + 19.0 + 5.0 * (z * (TAU / 512.0) + 0.7).sin() + 2.5 * (z * (TAU / 128.0) + 2.1).sin()
}

#[inline]
pub fn stream_w(z: f32) -> f32 {
    let on = smooth(-0.15, 0.25, (z * (TAU / 2048.0) + 0.5).sin() + 0.3);
    on * (2.0 + 1.0 * (z * (TAU / 1024.0) + 3.0).sin())
}

#[inline]
pub fn carve_one(h: f32, rn: f32, lv: f32, dep: f32, bank: f32) -> f32 {
    let mut o = h.min(lv - dep + dep * rn * rn);
    if rn > 1.0 {
        o = o.max(lv + 0.15 - bank * (rn - 1.15).max(0.0));
    }
    lerp(o, h, smooth(1.3, 1.6, rn))
}

#[derive(Clone, Copy, Debug)]
pub struct Lake {
    pub x: f32,
    pub z: f32,
    pub rx: f32,
    pub rz: f32,
    pub lv: f32,
}

#[derive(Clone, Debug)]
pub struct WaterUniforms {
    pub u_lake: [f32; NLAKE * 4],
    pub u_lake_lv: [f32; NLAKE * 4],
    pub u_strm: [f32; STRM_N],
}

#[derive(Clone, Debug)]
pub struct Terrain {
    pub seed: u32,
    pub table: Box<[u8; 65536]>,
    pub lakes: [Option<Lake>; NLAKE],
    pub strm: [f32; STRM_N],
}

impl Terrain {
    pub fn new(seed: u32) -> Self {
        let mut r = mulberry(seed ^ 0x5eed_1234);
        let mut table = vec![0u8; 65536].into_boxed_slice();
        for slot in table.iter_mut() {
            *slot = (r.next_f64() * 256.0).floor() as u8;
        }
        let table: Box<[u8; 65536]> = table
            .try_into()
            .expect("terrain noise table length is always 65536");
        let mut terrain = Self {
            seed,
            table,
            lakes: [None; NLAKE],
            strm: [0.0; STRM_N],
        };
        terrain.make_water(seed);
        terrain
    }

    pub fn make_water(&mut self, seed: u32) {
        let mut r = mulberry(seed ^ 0x1a4e5);
        for c in 0..NLAKE {
            let has = r.next_f64() < 0.62;
            let zc = ((c as f64 + 0.5) * (LAKE_CELL as f64) + (r.next_f64() - 0.5) * 90.0) as f32;
            let side: f32 = if r.next_f64() < 0.65 { -1.0 } else { 1.0 };
            let rx = (8.0 + r.next_f64() * 12.0) as f32;
            let rz = (rx as f64 * (1.1 + r.next_f64() * 0.7)) as f32;
            let off = if side < 0.0 {
                rx + 10.0 + (r.next_f64() * 18.0) as f32
            } else {
                rx + 34.0 + (r.next_f64() * 14.0) as f32
            };
            let xc = path_x(zc) + side * off;
            if !has {
                self.lakes[c] = None;
                continue;
            }
            let mut lv = 1e9_f32;
            for (dx, dz) in [(0.0, 0.0), (rx, 0.0), (-rx, 0.0), (0.0, rz), (0.0, -rz)] {
                lv = lv.min(self.base_height(xc + dx, zc + dz));
            }
            self.lakes[c] = Some(Lake {
                x: xc,
                z: zc,
                rx,
                rz,
                lv: lv + 0.35,
            });
        }

        let mut l = [0.0_f32; STRM_N];
        for (i, slot) in l.iter_mut().enumerate() {
            let z = (i as f32) * STRM_STEP;
            *slot = self.base_height(stream_x(z), z) - 0.45;
        }
        let pass = |src: &[f32; STRM_N], f: fn(f32, f32, f32) -> f32| -> [f32; STRM_N] {
            let mut o = [0.0_f32; STRM_N];
            for i in 0..STRM_N {
                o[i] = f(
                    src[(i + STRM_N - 1) % STRM_N],
                    src[i],
                    src[(i + 1) % STRM_N],
                );
            }
            o
        };
        let min3 = |a: f32, b: f32, c: f32| a.min(b).min(c);
        let avg3 = |a: f32, b: f32, c: f32| (a + b + c) / 3.0;
        l = pass(&l, min3);
        l = pass(&l, min3);
        l = pass(&l, avg3);
        l = pass(&l, avg3);
        self.strm = l;
    }

    #[inline]
    pub fn stream_level(&self, wz: f32) -> f32 {
        let f = wmod(wz) / STRM_STEP;
        let i = f.floor() as usize;
        let t = f - f.floor();
        lerp(self.strm[i % STRM_N], self.strm[(i + 1) % STRM_N], t)
    }

    pub fn carve(&self, mut h: f32, x: f32, wz: f32) -> f32 {
        let c0 = (wz / LAKE_CELL).floor() as isize;
        for dc in -1..=1 {
            let idx = (c0 + dc).rem_euclid(NLAKE as isize) as usize;
            if let Some(l) = &self.lakes[idx] {
                let mut dz = wz - l.z;
                dz -= (dz / WRAP).round() * WRAP;
                let rn = ((x - l.x) / l.rx).hypot(dz / l.rz);
                if rn < 1.6 {
                    h = carve_one(h, rn, l.lv, 1.6, 4.0);
                }
            }
        }
        let sw = stream_w(wz);
        if sw > 0.05 {
            let rn = (x - stream_x(wz)).abs() / sw;
            if rn < 1.6 {
                h = carve_one(h, rn, self.stream_level(wz), 0.8, 1.5);
            }
        }
        h
    }

    pub fn water_rn(&self, x: f32, z: f32) -> f32 {
        let wz = wmod(z);
        let mut best = 9.0_f32;
        let c0 = (wz / LAKE_CELL).floor() as isize;
        for dc in -1..=1 {
            let idx = (c0 + dc).rem_euclid(NLAKE as isize) as usize;
            if let Some(l) = &self.lakes[idx] {
                let mut dz = wz - l.z;
                dz -= (dz / WRAP).round() * WRAP;
                best = best.min(((x - l.x) / l.rx).hypot(dz / l.rz));
            }
        }
        let sw = stream_w(wz);
        if sw > 0.05 {
            best = best.min((x - stream_x(wz)).abs() / (sw + 0.8));
        }
        best
    }

    pub fn water_uniforms(&self) -> WaterUniforms {
        let mut u_lake = [0.0_f32; NLAKE * 4];
        let mut u_lake_lv = [0.0_f32; NLAKE * 4];
        for (i, lake) in self.lakes.iter().enumerate() {
            if let Some(l) = lake {
                u_lake[i * 4] = l.x;
                u_lake[i * 4 + 1] = l.z;
                u_lake[i * 4 + 2] = l.rx;
                u_lake[i * 4 + 3] = l.rz;
                u_lake_lv[i * 4] = l.lv;
                u_lake_lv[i * 4 + 1] = 1.0;
            }
        }
        WaterUniforms {
            u_lake,
            u_lake_lv,
            u_strm: self.strm,
        }
    }

    #[inline]
    pub fn nl(&self, x: i32, y: i32) -> f32 {
        self.table[(((y & 255) << 8) | (x & 255)) as usize] as f32 / 255.0
    }

    #[inline]
    pub fn vn_p(&self, px: f32, py: f32, per: i32, ox: i32, oy: i32) -> f32 {
        let fx_f = px.floor();
        let fy_f = py.floor();
        let fx = fx_f as i32;
        let fy = fy_f as i32;
        let tx = px - fx_f;
        let ty = py - fy_f;
        let ux = tx * tx * tx * (tx * (tx * 6.0 - 15.0) + 10.0);
        let uy = ty * ty * ty * (ty * (ty * 6.0 - 15.0) + 10.0);
        let m = per - 1;
        let ax = (fx & m) + ox;
        let ay = (fy & m) + oy;
        let bx = ((fx + 1) & m) + ox;
        let by = ((fy + 1) & m) + oy;
        let v00 = self.nl(ax, ay);
        let v10 = self.nl(bx, ay);
        let v01 = self.nl(ax, by);
        let v11 = self.nl(bx, by);
        lerp(lerp(v00, v10, ux), lerp(v01, v11, ux), uy)
    }

    #[inline]
    pub fn height(&self, x: f32, z: f32) -> f32 {
        self.carve(self.base_height(x, z), x, wmod(z))
    }

    #[inline]
    pub fn base_height(&self, x: f32, z: f32) -> f32 {
        let wz = wmod(z);
        let h = (self.vn_p(x / 128.0, wz / 128.0, 32, 17, 91) - 0.5) * 18.0
            + (self.vn_p(x / 32.0, wz / 32.0, 128, 101, 33) - 0.5) * 5.0
            + (self.vn_p(x / 16.0, wz / 16.0, 256, 0, 0) - 0.5) * 1.2;
        let d = (x - path_x(wz)).abs();
        h * lerp(0.3, 1.0, smooth(2.0, 30.0, d))
    }

    #[inline]
    pub fn grove(&self, x: f32, z: f32) -> f32 {
        self.vn_p(x / 70.0 + 300.0, wmod(z) / 70.0, 256, 0, 0)
    }
}

#[inline]
pub fn hex(s: &str) -> [f32; 3] {
    let v = u32::from_str_radix(&s[1..], 16).expect("valid #rrggbb hex color");
    [
        (((v >> 16) & 255) as f32 / 255.0).powf(2.2),
        (((v >> 8) & 255) as f32 / 255.0).powf(2.2),
        ((v & 255) as f32 / 255.0).powf(2.2),
    ]
}

#[derive(Clone, Copy, Debug)]
pub struct ThemeDef {
    pub fl: [f32; 8],
    pub bloom: [f32; 4],
    pub grass_base: &'static str,
    pub grass_h: f32,
    pub grass_tip: &'static str,
    pub flower: f32,
    pub soil: &'static str,
    pub snow: f32,
    pub path: &'static str,
    pub broad: (&'static str, &'static str, f32, f32),
    pub blossom: (&'static str, &'static str, f32, f32),
    pub needle: (&'static str, &'static str, f32, f32),
    pub orb: (&'static str, &'static str, f32, f32),
    pub bark: (&'static str, &'static str, f32),
    pub flower_a: &'static str,
    pub flower_b: &'static str,
    pub emis: (&'static str, f32),
    pub parts: [f32; 4],
    pub extra: [f32; 4],
    pub sky: (&'static str, f32),
    pub fog: (&'static str, f32),
    pub amb: (&'static str, f32),
    pub rock: (&'static str, &'static str, f32, f32),
    pub feat: [f32; 4],
    pub bare: f32,
}

pub const THEMES: [ThemeDef; NUM_THEMES] = [
    // 0 spring
    ThemeDef {
        fl: [5.0, 1.0, 7.0, 1.0, 9.0, 4.0, 1.0, 22.0],
        bloom: [1.0, 0.75, 0.25, 0.25],
        grass_base: "#2a541c",
        grass_h: 0.62,
        grass_tip: "#a4cc4e",
        flower: 0.13,
        soil: "#4a5a2a",
        snow: 0.0,
        path: "#8c7a58",
        broad: ("#3c7638", "#92c86c", 1.0, 0.0),
        blossom: ("#d97898", "#ffd2de", 1.0, 0.0),
        needle: ("#1e4a32", "#4f8a52", 1.0, 0.0),
        orb: ("#2a6a60", "#9affe0", 0.0, 0.0),
        bark: ("#5a4636", "#33271e", 0.0),
        flower_a: "#ffffff",
        flower_b: "#ffd84a",
        emis: ("#000000", 0.0),
        parts: [0.75, 0.0, 0.0, 0.0],
        extra: [0.35, 0.0, 0.0, 0.0],
        sky: ("#000000", 0.0),
        fog: ("#000000", 0.0),
        amb: ("#ffffff", 0.0),
        rock: ("#62665a", "#a8aa98", 0.0, 0.1),
        feat: [0.0, 1.0, 0.0, 1.0],
        bare: 0.0,
    },
    // 1 summer
    ThemeDef {
        fl: [0.0, 2.0, 3.0, 12.0, 11.0, 23.0, 1.0, 8.0],
        bloom: [0.85, 0.65, 0.2, 0.8],
        grass_base: "#1c4614",
        grass_h: 0.88,
        grass_tip: "#74aa3a",
        flower: 0.06,
        soil: "#36481e",
        snow: 0.0,
        path: "#8a7650",
        broad: ("#22522a", "#5c9a42", 1.0, 0.0),
        blossom: ("#2c6632", "#6aa84a", 1.0, 0.0),
        needle: ("#183c28", "#40744a", 1.0, 0.0),
        orb: ("#2a6a60", "#9affe0", 0.0, 0.0),
        bark: ("#54402f", "#30241b", 0.0),
        flower_a: "#e2484a",
        flower_b: "#f6f0ff",
        emis: ("#000000", 0.0),
        parts: [0.0, 0.0, 0.0, 0.0],
        extra: [1.0, 0.0, 0.0, 0.0],
        sky: ("#000000", 0.0),
        fog: ("#000000", 0.0),
        amb: ("#ffffff", 0.0),
        rock: ("#6a665a", "#b0a890", 0.0, 0.1),
        feat: [0.0, 0.8, 0.0, 1.0],
        bare: 0.0,
    },
    // 2 autumn
    ThemeDef {
        fl: [17.0, 18.0, 12.0, 17.0, 18.0, 1.0, 0.0, 23.0],
        bloom: [0.0, 0.4, 0.12, 1.0],
        grass_base: "#5e4220",
        grass_h: 0.7,
        grass_tip: "#d8b04a",
        flower: 0.02,
        soil: "#5a4428",
        snow: 0.0,
        path: "#7a6448",
        broad: ("#ac4e1a", "#f2aa3a", 0.72, 0.0),
        blossom: ("#961c16", "#ea5428", 0.8, 0.0),
        needle: ("#24442a", "#4a6e40", 1.0, 0.0),
        orb: ("#2a6a60", "#9affe0", 0.0, 0.0),
        bark: ("#4e3a2c", "#2c2018", 0.0),
        flower_a: "#e8d070",
        flower_b: "#c86a3a",
        emis: ("#000000", 0.0),
        parts: [0.0, 0.9, 0.0, 0.0],
        extra: [0.1, 0.0, 0.0, 0.0],
        sky: ("#000000", 0.0),
        fog: ("#000000", 0.0),
        amb: ("#ffffff", 0.0),
        rock: ("#5a544c", "#9c9282", 0.0, 0.15),
        feat: [1.0, 0.0, 0.0, 1.0],
        bare: 0.0,
    },
    // 3 winter
    ThemeDef {
        fl: [20.0, 20.0, 20.0, 20.0, 20.0, 20.0, 20.0, 20.0],
        bloom: [0.0, 0.22, 0.05, 0.85],
        grass_base: "#584830",
        grass_h: 0.4,
        grass_tip: "#d6cca4",
        flower: 0.0,
        soil: "#c4d0dc",
        snow: 1.0,
        path: "#9a9488",
        broad: ("#6a5a40", "#9a8a60", 0.0, 0.0),
        blossom: ("#6a4a40", "#9a7a60", 0.0, 0.0),
        needle: ("#183628", "#3a644a", 1.0, 0.0),
        orb: ("#2a6a60", "#9affe0", 0.0, 0.0),
        bark: ("#463a32", "#262019", 0.0),
        flower_a: "#ffffff",
        flower_b: "#ffffff",
        emis: ("#000000", 0.0),
        parts: [0.0, 0.0, 0.0, 0.0],
        extra: [0.0, 0.0, 0.0, 0.0],
        sky: ("#c8d8e8", 0.18),
        fog: ("#c0cede", 0.004),
        amb: ("#cfe0ff", 0.15),
        rock: ("#565c66", "#9aa4ae", 0.0, 0.1),
        feat: [0.0, 0.0, 0.0, 1.0],
        bare: 0.0,
    },
    // 4 hell
    ThemeDef {
        fl: [13.0, 14.0, 21.0, 14.0, 13.0, 21.0, 14.0, 13.0],
        bloom: [0.0, 0.45, 0.12, 1.0],
        grass_base: "#2a0505",
        grass_h: 0.42,
        grass_tip: "#d81a14",
        flower: 0.0,
        soil: "#1c0e0c",
        snow: 0.0,
        path: "#2c1a16",
        broad: ("#2a1410", "#4a2016", 0.0, 0.0),
        blossom: ("#2a1410", "#4a2016", 0.0, 0.0),
        needle: ("#1e1410", "#3a2016", 0.15, 0.0),
        orb: ("#2a6a60", "#9affe0", 0.0, 0.0),
        bark: ("#1c1513", "#0c0908", 1.0),
        flower_a: "#ff6a20",
        flower_b: "#ffb020",
        emis: ("#ff5a14", 1.0),
        parts: [0.0, 0.0, 0.9, 0.0],
        extra: [0.0, 0.25, 0.0, 0.0],
        sky: ("#4a0a04", 0.85),
        fog: ("#5a160a", 0.006),
        amb: ("#ff8a6a", 0.45),
        rock: ("#1a1212", "#3e2a24", 0.0, 0.3),
        feat: [0.0, 0.0, 0.0, 1.0],
        bare: 0.62,
    },
    // 5 otherworld
    ThemeDef {
        fl: [15.0, 16.0, 11.0, 15.0, 16.0, 4.0, 15.0, 16.0],
        bloom: [0.6, 0.6, 0.2, 1.0],
        grass_base: "#160e26",
        grass_h: 0.75,
        grass_tip: "#7a1ccc",
        flower: 0.05,
        soil: "#100c1e",
        snow: 0.0,
        path: "#2a1c4c",
        broad: ("#3a1a6a", "#a05cff", 0.85, 0.0),
        blossom: ("#1a5a7a", "#5ae0ff", 0.85, 0.0),
        needle: ("#1a2a5a", "#3a6aa0", 1.0, 0.0),
        orb: ("#14706a", "#80ffea", 1.0, 1.0),
        bark: ("#1c1834", "#0c0a1a", 0.0),
        flower_a: "#5affe0",
        flower_b: "#ff7ae8",
        emis: ("#3affd8", 0.0),
        parts: [0.0, 0.0, 0.0, 0.9],
        extra: [0.0, 0.75, 0.0, 0.0],
        sky: ("#1a0a3e", 0.7),
        fog: ("#2a1a50", 0.003),
        amb: ("#a890ff", 0.35),
        rock: ("#2a2450", "#5a50a0", 1.0, 0.0),
        feat: [0.0, 0.0, 0.0, 1.0],
        bare: 0.0,
    },
    // 6 desert
    ThemeDef {
        fl: [19.0, 19.0, 19.0, 19.0, 19.0, 19.0, 19.0, 19.0],
        bloom: [0.0, 0.12, 0.04, 1.0],
        grass_base: "#6a5a2a",
        grass_h: 0.45,
        grass_tip: "#d8c27a",
        flower: 0.0,
        soil: "#d4ae76",
        snow: 0.0,
        path: "#b08a5c",
        broad: ("#5a6a2a", "#8a9a4a", 0.6, 0.0),
        blossom: ("#c83a6a", "#ff9ac0", 1.0, 0.0),
        needle: ("#3a4a2a", "#6a7a4a", 1.0, 0.0),
        orb: ("#2a6a60", "#9affe0", 0.0, 0.0),
        bark: ("#6a5040", "#3a2a20", 0.0),
        flower_a: "#ffd84a",
        flower_b: "#ff7a4a",
        emis: ("#000000", 0.0),
        parts: [0.0, 0.0, 0.0, 0.0],
        extra: [0.0, 0.0, 0.0, 0.0],
        sky: ("#f0c890", 0.35),
        fog: ("#e0b888", 0.0035),
        amb: ("#ffe0b0", 0.22),
        rock: ("#8a4a2c", "#d8925a", 0.0, 1.0),
        feat: [0.0, 0.0, 1.0, 0.0],
        bare: 0.94,
    },
    // 7 heaven
    ThemeDef {
        fl: [40.0, 41.0, 3.0, 40.0, 10.0, 42.0, 8.0, 20.0],
        bloom: [0.0, 0.45, 0.3, 1.0],
        grass_base: "#98969f",
        grass_h: 0.7,
        grass_tip: "#eeeae0",
        flower: 0.05,
        soil: "#b0aeb0",
        snow: 0.0,
        path: "#bebcba",
        broad: ("#9e9cac", "#f2efe6", 1.0, 0.0),
        blossom: ("#a8a4b2", "#f6f2ea", 1.0, 0.0),
        needle: ("#9694a4", "#e8e8e2", 1.0, 0.0),
        orb: ("#b89c5c", "#f0e2b4", 1.0, 1.0),
        bark: ("#f2efe8", "#a6a4b2", 0.0),
        flower_a: "#f8f6f0",
        flower_b: "#dcbc74",
        emis: ("#e8bc6a", 0.0),
        parts: [0.6, 0.0, 0.0, 0.5],
        extra: [0.0, 0.0, 0.12, 0.0],
        sky: ("#e8e6e0", 0.85),
        fog: ("#dedad2", 0.006),
        amb: ("#f2ead8", 0.25),
        rock: ("#b2b0ba", "#f2f0ea", 1.0, 0.0),
        feat: [0.0, 0.6, 0.0, 1.0],
        bare: 0.0,
    },
    // 8 dark
    ThemeDef {
        fl: [43.0, 44.0, 45.0, 46.0, 43.0, 45.0, 13.0, 44.0],
        bloom: [0.0, 0.4, 0.25, 1.0],
        grass_base: "#060608",
        grass_h: 0.72,
        grass_tip: "#2c2a36",
        flower: 0.03,
        soil: "#040405",
        snow: 0.0,
        path: "#0a0a0c",
        broad: ("#060608", "#1e1c24", 1.0, 0.0),
        blossom: ("#08060a", "#221c2a", 1.0, 0.0),
        needle: ("#050507", "#18181e", 1.0, 0.0),
        orb: ("#0e0c16", "#d4ccff", 1.0, 1.0),
        bark: ("#18171c", "#060607", 0.0),
        flower_a: "#e8e4ff",
        flower_b: "#9a8ad8",
        emis: ("#cfc6ff", 0.0),
        parts: [0.0, 0.0, 0.0, 0.9],
        extra: [0.0, 0.35, 0.18, 0.0],
        sky: ("#000000", 0.95),
        fog: ("#060608", 0.007),
        amb: ("#c4c0dc", 0.3),
        rock: ("#060608", "#1e1d24", 1.0, 0.0),
        feat: [0.0, 0.0, 0.0, 1.0],
        bare: 0.0,
    },
];

pub const THEME_FLOWERS: [&[u8]; NUM_THEMES] = [
    &[
        5, 6, 7, 8, 1, 9, 4, 22, 36, 37, 25, 39, 26, 31, 10, 47, 49, 50, 51, 58,
    ],
    &[
        0, 2, 3, 12, 11, 23, 1, 8, 28, 29, 30, 32, 33, 35, 27, 26, 34, 47, 48, 52, 53, 54, 56, 57,
        59, 69,
    ],
    &[17, 18, 12, 23, 0, 32, 33, 34, 28, 1, 35, 55, 57, 67, 68],
    &[20, 38, 65, 66],
    &[13, 14, 21, 60],
    &[15, 16, 11, 4, 61],
    &[19, 34, 62, 63],
    &[40, 41, 42, 10, 8, 3, 20, 38, 35, 9, 49, 59],
    &[43, 44, 45, 46, 13, 64],
];

pub fn pack_theme(t: &ThemeDef) -> [f32; NSLOT * 4] {
    let mut o = [0.0_f32; NSLOT * 4];
    let put = |o: &mut [f32; NSLOT * 4], i: usize, rgb: [f32; 3], a: f32| {
        o[i * 4] = rgb[0];
        o[i * 4 + 1] = rgb[1];
        o[i * 4 + 2] = rgb[2];
        o[i * 4 + 3] = a;
    };
    put(&mut o, 0, hex(t.grass_base), t.grass_h);
    put(&mut o, 1, hex(t.grass_tip), t.flower);
    put(&mut o, 2, hex(t.soil), t.snow);
    put(&mut o, 3, hex(t.path), t.bare);
    let kinds = [t.broad, t.blossom, t.needle, t.orb];
    for (j, k) in kinds.iter().enumerate() {
        put(&mut o, 4 + j * 2, hex(k.0), k.2);
        put(&mut o, 5 + j * 2, hex(k.1), k.3);
    }
    put(&mut o, 12, hex(t.bark.0), t.bark.2);
    put(&mut o, 13, hex(t.bark.1), 0.0);
    put(&mut o, 14, hex(t.flower_a), 0.0);
    put(&mut o, 15, hex(t.flower_b), 0.0);
    put(&mut o, 16, hex(t.emis.0), t.emis.1);
    o[17 * 4..17 * 4 + 4].copy_from_slice(&t.parts);
    o[18 * 4..18 * 4 + 4].copy_from_slice(&t.extra);
    put(&mut o, 19, hex(t.sky.0), t.sky.1);
    put(&mut o, 20, hex(t.fog.0), t.fog.1);
    put(&mut o, 21, hex(t.amb.0), t.amb.1);
    put(&mut o, 22, hex(t.rock.0), t.rock.2);
    put(&mut o, 23, hex(t.rock.1), t.rock.3);
    o[24 * 4..24 * 4 + 4].copy_from_slice(&t.feat);
    o[25 * 4..25 * 4 + 8].copy_from_slice(&t.fl);
    put(&mut o, 27, [t.bloom[0], t.bloom[1], t.bloom[2]], t.bloom[3]);
    o
}

pub static THEME_PACK: LazyLock<[[f32; NSLOT * 4]; NUM_THEMES]> = LazyLock::new(|| {
    let mut packs = [[0.0_f32; NSLOT * 4]; NUM_THEMES];
    for i in 0..NUM_THEMES {
        packs[i] = pack_theme(&THEMES[i]);
    }
    packs
});

pub const NUM_SPECIES: usize = 47;

pub const SPECIES: [&str; NUM_SPECIES] = [
    "oak",
    "birch",
    "blossom",
    "pine",
    "dead",
    "lantern",
    "shroom",
    "crystal",
    "cactus",
    "magnolia",
    "apple",
    "jacaranda",
    "flametree",
    "laburnum",
    "wisteria",
    "orchard",
    "cherry",
    "plum",
    "pear",
    "persimmon",
    "orange",
    "goldapple",
    "pomegranate",
    "bush",
    "berrybush",
    "flowershrub",
    "holly",
    "juniper",
    "sage",
    "barrel",
    "emberbush",
    "coral",
    "thorn",
    "boulder",
    "cairn",
    "slabs",
    "hoodoo",
    "columns",
    "menhir",
    "floaters",
    "altar",
    "log",
    "stump",
    "toadstools",
    "ribs",
    "gate",
    "shards",
];

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpeciesId {
    Oak = 0,
    Birch = 1,
    Blossom = 2,
    Pine = 3,
    Dead = 4,
    Lantern = 5,
    Shroom = 6,
    Crystal = 7,
    Cactus = 8,
    Magnolia = 9,
    Apple = 10,
    Jacaranda = 11,
    Flametree = 12,
    Laburnum = 13,
    Wisteria = 14,
    Orchard = 15,
    Cherry = 16,
    Plum = 17,
    Pear = 18,
    Persimmon = 19,
    Orange = 20,
    Goldapple = 21,
    Pomegranate = 22,
    Bush = 23,
    Berrybush = 24,
    Flowershrub = 25,
    Holly = 26,
    Juniper = 27,
    Sage = 28,
    Barrel = 29,
    Emberbush = 30,
    Coral = 31,
    Thorn = 32,
    Boulder = 33,
    Cairn = 34,
    Slabs = 35,
    Hoodoo = 36,
    Columns = 37,
    Menhir = 38,
    Floaters = 39,
    Altar = 40,
    Log = 41,
    Stump = 42,
    Toadstools = 43,
    Ribs = 44,
    Gate = 45,
    Shards = 46,
}

impl SpeciesId {
    pub const ALL: [SpeciesId; NUM_SPECIES] = [
        Self::Oak,
        Self::Birch,
        Self::Blossom,
        Self::Pine,
        Self::Dead,
        Self::Lantern,
        Self::Shroom,
        Self::Crystal,
        Self::Cactus,
        Self::Magnolia,
        Self::Apple,
        Self::Jacaranda,
        Self::Flametree,
        Self::Laburnum,
        Self::Wisteria,
        Self::Orchard,
        Self::Cherry,
        Self::Plum,
        Self::Pear,
        Self::Persimmon,
        Self::Orange,
        Self::Goldapple,
        Self::Pomegranate,
        Self::Bush,
        Self::Berrybush,
        Self::Flowershrub,
        Self::Holly,
        Self::Juniper,
        Self::Sage,
        Self::Barrel,
        Self::Emberbush,
        Self::Coral,
        Self::Thorn,
        Self::Boulder,
        Self::Cairn,
        Self::Slabs,
        Self::Hoodoo,
        Self::Columns,
        Self::Menhir,
        Self::Floaters,
        Self::Altar,
        Self::Log,
        Self::Stump,
        Self::Toadstools,
        Self::Ribs,
        Self::Gate,
        Self::Shards,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        SPECIES[self as usize]
    }

    #[inline]
    pub const fn from_index(i: usize) -> Option<Self> {
        if i < NUM_SPECIES {
            Some(Self::ALL[i])
        } else {
            None
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        SPECIES
            .iter()
            .position(|&name| name == s)
            .map(|i| Self::ALL[i])
    }
}

pub const THEME_SPECIES: [&[(SpeciesId, f32)]; NUM_THEMES] = [
    &[
        (SpeciesId::Blossom, 26.0),
        (SpeciesId::Magnolia, 14.0),
        (SpeciesId::Apple, 14.0),
        (SpeciesId::Wisteria, 12.0),
        (SpeciesId::Oak, 18.0),
        (SpeciesId::Birch, 16.0),
    ],
    &[
        (SpeciesId::Oak, 28.0),
        (SpeciesId::Birch, 12.0),
        (SpeciesId::Pine, 11.0),
        (SpeciesId::Jacaranda, 11.0),
        (SpeciesId::Flametree, 10.0),
        (SpeciesId::Laburnum, 9.0),
        (SpeciesId::Cherry, 8.0),
        (SpeciesId::Plum, 7.0),
        (SpeciesId::Orange, 7.0),
    ],
    &[
        (SpeciesId::Blossom, 28.0),
        (SpeciesId::Oak, 22.0),
        (SpeciesId::Birch, 18.0),
        (SpeciesId::Orchard, 12.0),
        (SpeciesId::Pear, 9.0),
        (SpeciesId::Persimmon, 11.0),
    ],
    &[
        (SpeciesId::Pine, 50.0),
        (SpeciesId::Birch, 22.0),
        (SpeciesId::Oak, 16.0),
        (SpeciesId::Persimmon, 12.0),
    ],
    &[(SpeciesId::Dead, 78.0), (SpeciesId::Pomegranate, 22.0)],
    &[
        (SpeciesId::Shroom, 38.0),
        (SpeciesId::Crystal, 30.0),
        (SpeciesId::Lantern, 32.0),
    ],
    &[(SpeciesId::Cactus, 80.0), (SpeciesId::Dead, 20.0)],
    &[
        (SpeciesId::Birch, 26.0),
        (SpeciesId::Oak, 18.0),
        (SpeciesId::Pine, 15.0),
        (SpeciesId::Crystal, 12.0),
        (SpeciesId::Blossom, 13.0),
        (SpeciesId::Goldapple, 16.0),
    ],
    &[
        (SpeciesId::Dead, 30.0),
        (SpeciesId::Pine, 22.0),
        (SpeciesId::Oak, 18.0),
        (SpeciesId::Shroom, 15.0),
        (SpeciesId::Crystal, 15.0),
    ],
];

pub const THEME_SHRUBS: [&[(SpeciesId, f32)]; NUM_THEMES] = [
    &[
        (SpeciesId::Bush, 40.0),
        (SpeciesId::Flowershrub, 38.0),
        (SpeciesId::Berrybush, 22.0),
    ],
    &[
        (SpeciesId::Bush, 40.0),
        (SpeciesId::Berrybush, 34.0),
        (SpeciesId::Flowershrub, 26.0),
    ],
    &[
        (SpeciesId::Bush, 44.0),
        (SpeciesId::Berrybush, 36.0),
        (SpeciesId::Holly, 20.0),
    ],
    &[(SpeciesId::Juniper, 50.0), (SpeciesId::Holly, 50.0)],
    &[(SpeciesId::Emberbush, 100.0)],
    &[(SpeciesId::Coral, 100.0)],
    &[(SpeciesId::Sage, 55.0), (SpeciesId::Barrel, 45.0)],
    &[(SpeciesId::Bush, 100.0)],
    &[(SpeciesId::Thorn, 100.0)],
];

pub const THEME_ROCKS: [&[(SpeciesId, f32)]; NUM_THEMES] = [
    &[
        (SpeciesId::Boulder, 22.0),
        (SpeciesId::Cairn, 12.0),
        (SpeciesId::Slabs, 12.0),
        (SpeciesId::Log, 20.0),
        (SpeciesId::Stump, 16.0),
        (SpeciesId::Toadstools, 18.0),
    ],
    &[
        (SpeciesId::Boulder, 28.0),
        (SpeciesId::Slabs, 14.0),
        (SpeciesId::Cairn, 12.0),
        (SpeciesId::Log, 20.0),
        (SpeciesId::Stump, 16.0),
        (SpeciesId::Toadstools, 10.0),
    ],
    &[
        (SpeciesId::Boulder, 22.0),
        (SpeciesId::Cairn, 14.0),
        (SpeciesId::Slabs, 10.0),
        (SpeciesId::Log, 18.0),
        (SpeciesId::Stump, 14.0),
        (SpeciesId::Toadstools, 22.0),
    ],
    &[
        (SpeciesId::Boulder, 36.0),
        (SpeciesId::Cairn, 24.0),
        (SpeciesId::Log, 22.0),
        (SpeciesId::Stump, 18.0),
    ],
    &[
        (SpeciesId::Columns, 32.0),
        (SpeciesId::Hoodoo, 22.0),
        (SpeciesId::Boulder, 18.0),
        (SpeciesId::Ribs, 28.0),
    ],
    &[
        (SpeciesId::Floaters, 28.0),
        (SpeciesId::Menhir, 20.0),
        (SpeciesId::Altar, 18.0),
        (SpeciesId::Shards, 34.0),
    ],
    &[
        (SpeciesId::Hoodoo, 36.0),
        (SpeciesId::Boulder, 22.0),
        (SpeciesId::Slabs, 14.0),
        (SpeciesId::Ribs, 28.0),
    ],
    &[
        (SpeciesId::Columns, 28.0),
        (SpeciesId::Altar, 14.0),
        (SpeciesId::Floaters, 14.0),
        (SpeciesId::Menhir, 14.0),
        (SpeciesId::Gate, 30.0),
    ],
    &[
        (SpeciesId::Menhir, 26.0),
        (SpeciesId::Slabs, 16.0),
        (SpeciesId::Floaters, 14.0),
        (SpeciesId::Columns, 14.0),
        (SpeciesId::Gate, 16.0),
        (SpeciesId::Ribs, 14.0),
    ],
];

pub const ROCK_DENSITY: [f32; NUM_THEMES] = [0.22, 0.2, 0.24, 0.26, 0.4, 0.38, 0.5, 0.3, 0.34];

#[derive(Clone, Debug)]
pub struct ZoneVar {
    pub mood: u8,
    pub tree_k: f32,
    pub rock_k: f32,
    pub grass_k: f32,
    pub sea_k: f32,
    pub scat_k: f32,
    pub fog: f32,
    pub lum: f32,
    pub hue: f32,
    pub tint: [f32; 3],
    pub fl_seed: u32,
    pub sp_seed: u32,
    packs: [Option<[f32; NSLOT * 4]>; NUM_THEMES],
    species_tabs: [Option<Vec<(SpeciesId, f32)>>; NUM_THEMES],
    shrub_tabs: [Option<Vec<(SpeciesId, f32)>>; NUM_THEMES],
}

#[derive(Clone, Copy, Debug)]
pub struct ZoneFade {
    pub from: usize,
    pub t0: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct ZoneSlide {
    pub from: f32,
    pub to: f32,
    pub t0: f64,
}

#[derive(Clone, Debug)]
pub struct Zone {
    pub z: f32,
    pub th: usize,
    pub v: ZoneVar,
    pub fade: Option<ZoneFade>,
    pub slide: Option<ZoneSlide>,
}

#[derive(Clone, Copy, Debug)]
pub struct ZoneVarBlend {
    pub fog: f32,
    pub tint: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct ShaderView<'a> {
    pub a: usize,
    pub b: usize,
    pub c: usize,
    pub ia: usize,
    pub ib: usize,
    pub ic: usize,
    pub za: &'a Zone,
    pub zb: &'a Zone,
    pub zc: &'a Zone,
    pub b1: f32,
    pub b2: f32,
}

#[derive(Clone, Debug)]
pub struct Zones {
    pub r: Mulberry,
    pub list: Vec<Zone>,
    pub lock: i32,
}

impl Zones {
    pub fn new(seed: u32, start_z: f32) -> Self {
        let mut r = mulberry(seed ^ 0x2017);
        let th = if r.next_f64() < 0.5 { 0 } else { 1 };
        let mut zones = Self {
            r,
            list: Vec::new(),
            lock: -1,
        };
        let v = zones.make_var(true);
        zones.list.push(Zone {
            z: start_z - 400.0,
            th,
            v,
            fade: None,
            slide: None,
        });
        zones.extend(start_z + 2000.0);
        zones
    }

    pub fn pick_next(&mut self, prev: usize) -> usize {
        if self.lock >= 0 {
            return self.lock as usize;
        }
        let u = self.r.next_f64();
        if prev <= 3 && u < 0.62 {
            return (prev + 1) % 4;
        }
        if u < 0.8 {
            const REALMS: [usize; 5] = [4, 5, 6, 7, 8];
            let idx = (self.r.next_f64() * 4.999).floor() as usize;
            return REALMS[idx];
        }
        let mut k;
        loop {
            k = (self.r.next_f64() * 4.0).floor() as usize;
            if k != prev {
                break;
            }
        }
        if prev >= 4 {
            (self.r.next_f64() * 4.0).floor() as usize
        } else {
            k
        }
    }

    pub fn make_var(&mut self, first: bool) -> ZoneVar {
        let u = if first { 0.0 } else { self.r.next_f64() };
        let mood: u8 = if u < 0.34 {
            0
        } else if u < 0.5 {
            1
        } else if u < 0.63 {
            2
        } else if u < 0.74 {
            3
        } else if u < 0.84 {
            4
        } else if u < 0.93 {
            5
        } else {
            6
        };
        let mut j = |a: f64| -> f32 { (1.0 + (self.r.next_f64() - 0.5) * 2.0 * a) as f32 };
        let mut tree_k = j(0.2);
        let mut rock_k = j(0.25);
        let mut grass_k = j(0.1);
        let mut sea_k = j(0.3);
        let mut scat_k = j(0.3);
        let mut fog = 0.0_f32;
        let lum = ((self.r.next_f64() - 0.5) * 2.0) as f32;
        let hue = ((self.r.next_f64() - 0.5) * 2.0) as f32;
        let fl_seed = (self.r.next_f64() * 1e9).floor() as u32;
        let sp_seed = (self.r.next_f64() * 1e9).floor() as u32;
        let tw = self.r.next_f64();
        let tint = if tw < 0.33 {
            [1.05, 1.0, 0.93]
        } else if tw < 0.66 {
            [0.95, 0.99, 1.05]
        } else {
            [1.0, 1.0, 1.0]
        };
        if mood == 1 {
            tree_k = 0.18;
            rock_k *= 0.6;
            grass_k *= 0.82;
            sea_k *= 0.4;
            scat_k *= 0.6;
        } else if mood == 2 {
            tree_k = 1.9;
            grass_k *= 1.04;
            sea_k *= 0.5;
            scat_k *= 1.2;
        } else if mood == 3 {
            grass_k *= 1.32;
            tree_k *= 0.65;
            sea_k *= 0.6;
        } else if mood == 4 {
            sea_k *= 2.4;
            scat_k *= 1.6;
            tree_k *= 0.6;
        } else if mood == 5 {
            fog = 0.0055;
            tree_k *= 0.8;
        } else if mood == 6 {
            rock_k = 2.6;
            tree_k *= 0.45;
            grass_k *= 0.9;
        }
        ZoneVar {
            mood,
            tree_k,
            rock_k,
            grass_k,
            sea_k,
            scat_k,
            fog,
            lum,
            hue,
            tint,
            fl_seed,
            sp_seed,
            packs: [None; NUM_THEMES],
            species_tabs: std::array::from_fn(|_| None),
            shrub_tabs: std::array::from_fn(|_| None),
        }
    }

    pub fn mk(&mut self, z: f32, th: usize) -> Zone {
        let v = self.make_var(false);
        Zone {
            z,
            th,
            v,
            fade: None,
            slide: None,
        }
    }

    pub fn zone_at(&self, z: f32, th: Option<usize>) -> &Zone {
        let i = self.index(z);
        let a = &self.list[i];
        let b = self.list.get(i + 1);
        let c = if i > 0 { self.list.get(i - 1) } else { None };
        let Some(target) = th else {
            return a;
        };
        if a.th == target {
            return a;
        }
        if let Some(zb) = b
            && zb.th == target
            && zb.z - z < ZONE_HALF + 2.0
        {
            return zb;
        }
        if let Some(zc) = c
            && zc.th == target
            && z - a.z < ZONE_HALF + 2.0
        {
            return zc;
        }
        a
    }

    pub fn zone_at_mut(&mut self, z: f32, th: Option<usize>) -> &mut Zone {
        let i = self.index(z);
        let chosen = {
            let a = &self.list[i];
            let b = self.list.get(i + 1);
            let c = if i > 0 { self.list.get(i - 1) } else { None };
            match th {
                None => i,
                Some(target) if a.th == target => i,
                Some(target) => {
                    if let Some(zb) = b {
                        if zb.th == target && zb.z - z < ZONE_HALF + 2.0 {
                            i + 1
                        } else if let Some(zc) = c {
                            if zc.th == target && z - a.z < ZONE_HALF + 2.0 {
                                i - 1
                            } else {
                                i
                            }
                        } else {
                            i
                        }
                    } else if let Some(zc) = c {
                        if zc.th == target && z - a.z < ZONE_HALF + 2.0 {
                            i - 1
                        } else {
                            i
                        }
                    } else {
                        i
                    }
                }
            }
        };
        &mut self.list[chosen]
    }

    pub fn var_at(&self, z: f32) -> ZoneVarBlend {
        let i = self.index(z);
        let a = &self.list[i];
        let b = self.list.get(i + 1);
        let mut t = match b {
            Some(zb) => smooth(zb.z - ZONE_HALF, zb.z + ZONE_HALF, z),
            None => 0.0,
        };
        let mut zn_a = a;
        let mut zn_b = b;
        if z < a.z + ZONE_HALF && i > 0 {
            zn_b = Some(a);
            zn_a = &self.list[i - 1];
            t = smooth(a.z - ZONE_HALF, a.z + ZONE_HALF, z);
        }
        if zn_b.is_none() {
            t = 0.0;
        }
        let va = &zn_a.v;
        let vb = match zn_b {
            Some(zb) => &zb.v,
            None => va,
        };
        ZoneVarBlend {
            fog: lerp(va.fog, vb.fog, t),
            tint: [
                lerp(va.tint[0], vb.tint[0], t),
                lerp(va.tint[1], vb.tint[1], t),
                lerp(va.tint[2], vb.tint[2], t),
            ],
        }
    }

    pub fn extend(&mut self, z: f32) {
        while self.list.last().is_none_or(|last| last.z < z) {
            let (last_z, last_th) = {
                let last = self.list.last().expect("zones list is non-empty");
                (last.z, last.th)
            };
            let len = (260.0 + self.r.next_f64() * 160.0) as f32;
            let next_th = self.pick_next(last_th);
            let zn = self.mk(last_z + len, next_th);
            self.list.push(zn);
        }
    }

    pub fn index(&self, z: f32) -> usize {
        let mut i = self.list.len().saturating_sub(1);
        while i > 0 && self.list[i].z > z {
            i -= 1;
        }
        i
    }

    #[inline]
    pub fn fade_of(zn: &Zone, now_ms: f64) -> f32 {
        match zn.fade {
            None => 1.0,
            Some(fade) => smooth_f64(0.5, 0.86, (now_ms - fade.t0) / ZONE_FADE_MS) as f32,
        }
    }

    pub fn weights_at(&self, z: f32, final_flag: bool, now_ms: f64) -> [f32; NUM_THEMES] {
        let mut w = [0.0_f32; NUM_THEMES];
        let add = |w: &mut [f32; NUM_THEMES], zn: &Zone, x: f32| {
            if x <= 0.0 {
                return;
            }
            let f = if final_flag {
                1.0
            } else {
                Self::fade_of(zn, now_ms)
            };
            if f < 1.0 {
                if let Some(fade) = zn.fade {
                    w[fade.from] += x * (1.0 - f);
                    w[zn.th] += x * f;
                } else {
                    w[zn.th] += x;
                }
            } else {
                w[zn.th] += x;
            }
        };
        let i = self.index(z);
        let a = &self.list[i];
        let b = self.list.get(i + 1);
        let t = match b {
            Some(zb) => smooth(zb.z - ZONE_HALF, zb.z + ZONE_HALF, z),
            None => 0.0,
        };
        let tb = if z < a.z + ZONE_HALF && i > 0 {
            1.0 - smooth(a.z - ZONE_HALF, a.z + ZONE_HALF, z)
        } else {
            0.0
        };
        if tb > 0.0 {
            add(&mut w, &self.list[i - 1], tb);
            add(&mut w, a, 1.0 - tb);
        } else {
            add(&mut w, a, 1.0 - t);
            if let Some(zb) = b {
                add(&mut w, zb, t);
            }
        }
        w
    }

    pub fn set_lock(&mut self, k: i32, cam_z: f32, instant: bool, now_ms: f64) {
        self.lock = k;
        if k >= 0 {
            let ku = k as usize;
            for zn in self.list.iter_mut() {
                if zn.th == ku && zn.fade.is_none() {
                    continue;
                }
                let from = match zn.fade {
                    Some(fade) if Self::fade_of(zn, now_ms) < 0.5 => fade.from,
                    _ => zn.th,
                };
                if from == ku {
                    zn.fade = None;
                    zn.th = ku;
                    continue;
                }
                zn.fade = Some(ZoneFade { from, t0: now_ms });
                zn.th = ku;
                if instant {
                    zn.fade = None;
                }
            }
        } else {
            let far = cam_z + 300.0 + ZONE_HALF;
            let i = self.index(far);
            self.list.truncate(i + 1);
            let (last_z, last_th) = (self.list[i].z, self.list[i].th);
            let next_th = self.pick_next(last_th);
            let zn = self.mk(far.max(last_z + 120.0), next_th);
            self.list.push(zn);
        }
        self.extend(cam_z + 2000.0);
    }

    pub fn step(&mut self, cam_z: f32, now_ms: f64) {
        for zn in self.list.iter_mut() {
            if let Some(fade) = zn.fade
                && now_ms - fade.t0 >= ZONE_FADE_MS
            {
                zn.fade = None;
            }
            if let Some(slide) = zn.slide {
                let u = ((now_ms - slide.t0) / 5000.0).min(1.0);
                let e = (1.0 - (1.0 - u).powi(3)) as f32;
                zn.z = lerp(slide.from, slide.to, e);
                if u >= 1.0 {
                    zn.slide = None;
                }
            }
        }
        for i in 1..self.list.len() {
            let min_z = self.list[i - 1].z + 2.0 * ZONE_HALF + 10.0;
            if self.list[i].z < min_z {
                self.list[i].z = min_z;
            }
        }
        self.extend(cam_z + 2000.0);
        while self.list.len() > 3 && self.list[2].z < cam_z - 400.0 {
            self.list.remove(0);
        }
    }

    pub fn shader_view(&self, cam_z: f32) -> ShaderView<'_> {
        let i = self.index(cam_z - 50.0);
        let a = &self.list[i];
        let b = &self.list[i + 1];
        let c = &self.list[i + 2];
        ShaderView {
            a: a.th,
            b: b.th,
            c: c.th,
            ia: i,
            ib: i + 1,
            ic: i + 2,
            za: a,
            zb: b,
            zc: c,
            b1: b.z - cam_z,
            b2: c.z - cam_z,
        }
    }
}

pub fn compute_zone_pack(v: &ZoneVar, th: usize) -> [f32; NSLOT * 4] {
    let mut o = THEME_PACK[th];
    let realm = th >= 7;
    let lum = 1.0 + v.lum * if realm { 0.05 } else { 0.08 };
    let hue = if realm {
        [1.0, 1.0, 1.0]
    } else if v.hue > 0.0 {
        [1.0 + 0.07 * v.hue, 1.0 + 0.03 * v.hue, 1.0 - 0.1 * v.hue]
    } else {
        [1.0 + 0.05 * v.hue, 1.0, 1.0 - 0.07 * v.hue]
    };
    for sl in [0usize, 1] {
        for c in 0..3 {
            o[sl * 4 + c] = (o[sl * 4 + c] * lum * hue[c]).max(0.0);
        }
    }
    for sl in [4usize, 5] {
        for c in 0..3 {
            o[sl * 4 + c] *= 1.0 + v.lum * 0.05;
        }
    }
    o[3] = (o[3] * v.grass_k).clamp(0.12, 1.25);
    o[27 * 4 + 1] = (o[27 * 4 + 1] * v.sea_k).min(1.0);
    o[27 * 4 + 2] = (o[27 * 4 + 2] * v.scat_k).min(1.0);
    let mut pool = THEME_FLOWERS[th].to_vec();
    let mut r = mulberry(v.fl_seed ^ ((th as u32).wrapping_mul(7919)));
    for i in (1..pool.len()).rev() {
        let k = (r.next_f64() * ((i + 1) as f64)).floor() as usize;
        pool.swap(i, k);
    }
    let n = pool.len().min(3 + (r.next_f64() * 4.0).floor() as usize);
    let pick = &pool[..n];
    for i in 0..8 {
        let idx = if i < n {
            i
        } else {
            let a = r.next_f64();
            let b = r.next_f64();
            (a * b * (n as f64)).floor() as usize
        };
        o[25 * 4 + i] = pick[idx] as f32;
    }
    o
}

pub fn zone_pack(zn: &mut Zone, th: usize) -> [f32; NSLOT * 4] {
    if let Some(pack) = zn.v.packs[th] {
        return pack;
    }
    let pack = compute_zone_pack(&zn.v, th);
    zn.v.packs[th] = Some(pack);
    pack
}

pub fn compute_zone_species(v: &ZoneVar, th: usize) -> Vec<(SpeciesId, f32)> {
    let mut r = mulberry(v.sp_seed ^ ((th as u32).wrapping_mul(104_729)));
    THEME_SPECIES[th]
        .iter()
        .map(|&(sp, w)| (sp, w * (0.3 + 1.4 * r.next_f64() as f32)))
        .collect()
}

pub fn zone_species(v: &mut ZoneVar, th: usize) -> &[(SpeciesId, f32)] {
    if v.species_tabs[th].is_none() {
        let tab = compute_zone_species(v, th);
        v.species_tabs[th] = Some(tab);
    }
    v.species_tabs[th].as_deref().unwrap()
}

pub fn compute_zone_shrubs(v: &ZoneVar, th: usize) -> Vec<(SpeciesId, f32)> {
    let mut r = mulberry(v.sp_seed ^ ((th as u32).wrapping_mul(7907).wrapping_add(13)));
    THEME_SHRUBS[th]
        .iter()
        .map(|&(sp, w)| (sp, w * (0.3 + 1.4 * r.next_f64() as f32)))
        .collect()
}

pub fn zone_shrubs(v: &mut ZoneVar, th: usize) -> &[(SpeciesId, f32)] {
    if v.shrub_tabs[th].is_none() {
        let tab = compute_zone_shrubs(v, th);
        v.shrub_tabs[th] = Some(tab);
    }
    v.shrub_tabs[th].as_deref().unwrap()
}

#[derive(Clone, Copy, Debug)]
pub struct TodDef {
    pub el: f32,
    pub az: f32,
    pub sun: &'static str,
    pub si: f32,
    pub zen: &'static str,
    pub hor: &'static str,
    pub amb: &'static str,
    pub ai: f32,
    pub gnd: &'static str,
    pub fog: &'static str,
    pub mist: f32,
    pub cloud: &'static str,
    pub stars: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct RealmTodDef {
    pub el: f32,
    pub sun: &'static str,
    pub si: f32,
    pub zen: &'static str,
    pub hor: &'static str,
    pub amb: &'static str,
    pub ai: f32,
    pub gnd: &'static str,
    pub fog: &'static str,
    pub mist: f32,
    pub cloud: &'static str,
    pub stars: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct TodState {
    pub el: f32,
    pub az: f32,
    pub sun: [f32; 3],
    pub si: f32,
    pub zen: [f32; 3],
    pub hor: [f32; 3],
    pub amb: [f32; 3],
    pub ai: f32,
    pub gnd: [f32; 3],
    pub fog: [f32; 3],
    pub mist: f32,
    pub cloud: [f32; 3],
    pub stars: f32,
    pub night: f32,
    pub morning: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct RealmTodState {
    pub el: f32,
    pub sun: [f32; 3],
    pub si: f32,
    pub zen: [f32; 3],
    pub hor: [f32; 3],
    pub amb: [f32; 3],
    pub ai: f32,
    pub gnd: [f32; 3],
    pub fog: [f32; 3],
    pub mist: f32,
    pub cloud: [f32; 3],
    pub stars: f32,
}

pub const TOD: [TodDef; 4] = [
    TodDef {
        el: 0.2,
        az: -1.15,
        sun: "#ffc690",
        si: 1.05,
        zen: "#6a8ec8",
        hor: "#f2caa0",
        amb: "#8fa6c6",
        ai: 0.62,
        gnd: "#6a6250",
        fog: "#e6d2bc",
        mist: 0.35,
        cloud: "#fff0e0",
        stars: 0.0,
    },
    TodDef {
        el: 1.0,
        az: -0.2,
        sun: "#fff2dc",
        si: 1.25,
        zen: "#3a78cc",
        hor: "#a8d0ea",
        amb: "#9ab8da",
        ai: 0.72,
        gnd: "#6a6a50",
        fog: "#b6d2e6",
        mist: 0.0,
        cloud: "#ffffff",
        stars: 0.0,
    },
    TodDef {
        el: 0.09,
        az: 1.25,
        sun: "#ff8c4c",
        si: 1.1,
        zen: "#38387a",
        hor: "#ff8a52",
        amb: "#8a6a8a",
        ai: 0.55,
        gnd: "#5a4038",
        fog: "#d88a6a",
        mist: 0.12,
        cloud: "#ffb08a",
        stars: 0.15,
    },
    TodDef {
        el: -0.5,
        az: 0.6,
        sun: "#8aa2d6",
        si: 0.42,
        zen: "#040a1a",
        hor: "#14223c",
        amb: "#24324e",
        ai: 0.55,
        gnd: "#141820",
        fog: "#16223a",
        mist: 0.2,
        cloud: "#2a3450",
        stars: 1.0,
    },
];

pub const REALM_TOD: [(usize, RealmTodDef); 2] = [
    (
        7,
        RealmTodDef {
            el: 0.85,
            sun: "#f6eedc",
            si: 0.72,
            zen: "#dcdad6",
            hor: "#ece9e2",
            amb: "#c4c2ca",
            ai: 0.6,
            gnd: "#a4a2a6",
            fog: "#dedad4",
            mist: 0.3,
            cloud: "#f2f0ea",
            stars: 0.0,
        },
    ),
    (
        8,
        RealmTodDef {
            el: 0.7,
            sun: "#8a8698",
            si: 0.55,
            zen: "#000000",
            hor: "#101016",
            amb: "#2a2834",
            ai: 0.5,
            gnd: "#08080a",
            fog: "#060608",
            mist: 0.25,
            cloud: "#0c0c10",
            stars: 0.0,
        },
    ),
];

pub static TODC: LazyLock<[TodState; 4]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let t = &TOD[i];
        TodState {
            el: t.el,
            az: t.az,
            sun: hex(t.sun),
            si: t.si,
            zen: hex(t.zen),
            hor: hex(t.hor),
            amb: hex(t.amb),
            ai: t.ai,
            gnd: hex(t.gnd),
            fog: hex(t.fog),
            mist: t.mist,
            cloud: hex(t.cloud),
            stars: t.stars,
            night: clamp01(1.0 - (t.el + 0.12) / 0.3),
            morning: false,
        }
    })
});

pub static REALM_TODC: LazyLock<[(usize, RealmTodState); 2]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let (k, t) = REALM_TOD[i];
        (
            k,
            RealmTodState {
                el: t.el,
                sun: hex(t.sun),
                si: t.si,
                zen: hex(t.zen),
                hor: hex(t.hor),
                amb: hex(t.amb),
                ai: t.ai,
                gnd: hex(t.gnd),
                fog: hex(t.fog),
                mist: t.mist,
                cloud: hex(t.cloud),
                stars: t.stars,
            },
        )
    })
});

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

pub fn realm_tod(base: TodState, w: &[f32; NUM_THEMES]) -> TodState {
    let mut r = base;
    for &(k, b) in REALM_TODC.iter() {
        let a = w[k] * if k == 8 { 0.97 } else { 0.9 };
        if a <= 0.001 {
            continue;
        }
        let el = lerp(r.el, b.el, a);
        r = TodState {
            el,
            az: r.az,
            sun: lerp3(r.sun, b.sun, a),
            si: lerp(r.si, b.si, a),
            zen: lerp3(r.zen, b.zen, a),
            hor: lerp3(r.hor, b.hor, a),
            amb: lerp3(r.amb, b.amb, a),
            ai: lerp(r.ai, b.ai, a),
            gnd: lerp3(r.gnd, b.gnd, a),
            fog: lerp3(r.fog, b.fog, a),
            mist: lerp(r.mist, b.mist, a),
            cloud: lerp3(r.cloud, b.cloud, a),
            stars: lerp(r.stars, b.stars, a),
            night: clamp01(1.0 - (el + 0.12) / 0.3),
            morning: r.morning,
        };
    }
    r
}

pub fn tod_sample(p: f32) -> TodState {
    let q = ((p % 4.0) + 4.0) % 4.0;
    let i = q.floor() as usize;
    let j = (i + 1) % 4;
    let f = smooth(0.35, 1.0, q - q.floor());
    let a = TODC[i];
    let b = TODC[j];
    let el = lerp(a.el, b.el, f);
    TodState {
        el,
        az: lerp(a.az, b.az, f),
        sun: lerp3(a.sun, b.sun, f),
        si: lerp(a.si, b.si, f),
        zen: lerp3(a.zen, b.zen, f),
        hor: lerp3(a.hor, b.hor, f),
        amb: lerp3(a.amb, b.amb, f),
        ai: lerp(a.ai, b.ai, f),
        gnd: lerp3(a.gnd, b.gnd, f),
        fog: lerp3(a.fog, b.fog, f),
        mist: lerp(a.mist, b.mist, f),
        cloud: lerp3(a.cloud, b.cloud, f),
        stars: lerp(a.stars, b.stars, f),
        night: clamp01(1.0 - (el + 0.12) / 0.3),
        morning: false,
    }
}

pub const NUM_WX_KEYS: usize = 13;

pub const WX_KEYS: [&str; NUM_WX_KEYS] = [
    "cloud", "rain", "drop", "snow", "flake", "blow", "fog", "mist", "storm", "thunder", "bow",
    "dust", "ash",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WeatherKind {
    Clear,
    Cloudy,
    Overcast,
    Drizzle,
    Rain,
    Downpour,
    Sunshower,
    Storm,
    Thunder,
    LightSnow,
    Snow,
    Blizzard,
    Fog,
    Mist,
    Sandstorm,
    Ashfall,
    Rainbow,
}

impl WeatherKind {
    pub const ALL: [WeatherKind; 17] = [
        Self::Clear,
        Self::Cloudy,
        Self::Overcast,
        Self::Drizzle,
        Self::Rain,
        Self::Downpour,
        Self::Sunshower,
        Self::Storm,
        Self::Thunder,
        Self::LightSnow,
        Self::Snow,
        Self::Blizzard,
        Self::Fog,
        Self::Mist,
        Self::Sandstorm,
        Self::Ashfall,
        Self::Rainbow,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Cloudy => "cloudy",
            Self::Overcast => "overcast",
            Self::Drizzle => "drizzle",
            Self::Rain => "rain",
            Self::Downpour => "downpour",
            Self::Sunshower => "sunshower",
            Self::Storm => "storm",
            Self::Thunder => "thunder",
            Self::LightSnow => "lightsnow",
            Self::Snow => "snow",
            Self::Blizzard => "blizzard",
            Self::Fog => "fog",
            Self::Mist => "mist",
            Self::Sandstorm => "sandstorm",
            Self::Ashfall => "ashfall",
            Self::Rainbow => "rainbow",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "clear" => Some(Self::Clear),
            "cloudy" => Some(Self::Cloudy),
            "overcast" => Some(Self::Overcast),
            "drizzle" => Some(Self::Drizzle),
            "rain" => Some(Self::Rain),
            "downpour" => Some(Self::Downpour),
            "sunshower" => Some(Self::Sunshower),
            "storm" => Some(Self::Storm),
            "thunder" => Some(Self::Thunder),
            "lightsnow" => Some(Self::LightSnow),
            "snow" => Some(Self::Snow),
            "blizzard" => Some(Self::Blizzard),
            "fog" => Some(Self::Fog),
            "mist" => Some(Self::Mist),
            "sandstorm" => Some(Self::Sandstorm),
            "ashfall" => Some(Self::Ashfall),
            "rainbow" => Some(Self::Rainbow),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeatherMode {
    Auto,
    Fixed(WeatherKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoltKind {
    Bolt,
    Sheet,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WxValues {
    pub cloud: f32,
    pub rain: f32,
    pub drop: f32,
    pub snow: f32,
    pub flake: f32,
    pub blow: f32,
    pub fog: f32,
    pub mist: f32,
    pub storm: f32,
    pub thunder: f32,
    pub bow: f32,
    pub dust: f32,
    pub ash: f32,
}

impl WxValues {
    pub const ZERO: Self = Self {
        cloud: 0.0,
        rain: 0.0,
        drop: 0.0,
        snow: 0.0,
        flake: 0.0,
        blow: 0.0,
        fog: 0.0,
        mist: 0.0,
        storm: 0.0,
        thunder: 0.0,
        bow: 0.0,
        dust: 0.0,
        ash: 0.0,
    };

    #[inline]
    pub const fn get(&self, idx: usize) -> f32 {
        match idx {
            0 => self.cloud,
            1 => self.rain,
            2 => self.drop,
            3 => self.snow,
            4 => self.flake,
            5 => self.blow,
            6 => self.fog,
            7 => self.mist,
            8 => self.storm,
            9 => self.thunder,
            10 => self.bow,
            11 => self.dust,
            12 => self.ash,
            _ => 0.0,
        }
    }

    #[inline]
    pub fn set(&mut self, idx: usize, v: f32) {
        match idx {
            0 => self.cloud = v,
            1 => self.rain = v,
            2 => self.drop = v,
            3 => self.snow = v,
            4 => self.flake = v,
            5 => self.blow = v,
            6 => self.fog = v,
            7 => self.mist = v,
            8 => self.storm = v,
            9 => self.thunder = v,
            10 => self.bow = v,
            11 => self.dust = v,
            12 => self.ash = v,
            _ => {}
        }
    }
}

pub const fn wx_preset(kind: WeatherKind) -> WxValues {
    match kind {
        WeatherKind::Clear => WxValues {
            cloud: 0.04,
            ..WxValues::ZERO
        },
        WeatherKind::Cloudy => WxValues {
            cloud: 0.42,
            ..WxValues::ZERO
        },
        WeatherKind::Overcast => WxValues {
            cloud: 0.86,
            fog: 0.12,
            ..WxValues::ZERO
        },
        WeatherKind::Drizzle => WxValues {
            cloud: 0.8,
            rain: 0.38,
            drop: 0.25,
            fog: 0.22,
            mist: 0.3,
            ..WxValues::ZERO
        },
        WeatherKind::Rain => WxValues {
            cloud: 0.9,
            rain: 0.75,
            drop: 0.65,
            ..WxValues::ZERO
        },
        WeatherKind::Downpour => WxValues {
            cloud: 1.0,
            rain: 1.0,
            drop: 1.0,
            storm: 0.45,
            fog: 0.25,
            ..WxValues::ZERO
        },
        WeatherKind::Sunshower => WxValues {
            cloud: 0.22,
            rain: 0.5,
            drop: 0.55,
            bow: 0.6,
            ..WxValues::ZERO
        },
        WeatherKind::Storm => WxValues {
            cloud: 1.0,
            rain: 0.9,
            drop: 0.9,
            storm: 1.0,
            ..WxValues::ZERO
        },
        WeatherKind::Thunder => WxValues {
            cloud: 1.0,
            rain: 1.0,
            drop: 1.0,
            storm: 1.0,
            thunder: 1.0,
            ..WxValues::ZERO
        },
        WeatherKind::LightSnow => WxValues {
            cloud: 0.68,
            snow: 0.45,
            flake: 0.55,
            ..WxValues::ZERO
        },
        WeatherKind::Snow => WxValues {
            cloud: 0.85,
            snow: 0.85,
            flake: 1.0,
            ..WxValues::ZERO
        },
        WeatherKind::Blizzard => WxValues {
            cloud: 1.0,
            snow: 1.0,
            flake: 0.75,
            blow: 1.0,
            storm: 1.0,
            fog: 0.6,
            ..WxValues::ZERO
        },
        WeatherKind::Fog => WxValues {
            cloud: 0.45,
            fog: 1.0,
            mist: 0.4,
            ..WxValues::ZERO
        },
        WeatherKind::Mist => WxValues {
            cloud: 0.12,
            mist: 1.0,
            fog: 0.2,
            ..WxValues::ZERO
        },
        WeatherKind::Sandstorm => WxValues {
            cloud: 0.35,
            dust: 1.0,
            storm: 0.85,
            fog: 0.55,
            ..WxValues::ZERO
        },
        WeatherKind::Ashfall => WxValues {
            cloud: 0.7,
            ash: 1.0,
            fog: 0.3,
            ..WxValues::ZERO
        },
        WeatherKind::Rainbow => WxValues {
            cloud: 0.18,
            bow: 1.0,
            ..WxValues::ZERO
        },
    }
}

pub const WX_RATE: [(f32, f32); NUM_WX_KEYS] = [
    (1.0 / 14.0, 1.0 / 30.0), // cloud
    (1.0 / 7.0, 1.0 / 9.0),   // rain
    (1.0 / 6.0, 1.0 / 6.0),   // drop
    (1.0 / 10.0, 1.0 / 14.0), // snow
    (1.0 / 8.0, 1.0 / 8.0),   // flake
    (1.0 / 8.0, 1.0 / 10.0),  // blow
    (1.0 / 16.0, 1.0 / 26.0), // fog
    (1.0 / 18.0, 1.0 / 30.0), // mist
    (1.0 / 8.0, 1.0 / 12.0),  // storm
    (1.0 / 6.0, 1.0 / 8.0),   // thunder
    (1.0 / 10.0, 1.0 / 14.0), // bow
    (1.0 / 9.0, 1.0 / 14.0),  // dust
    (1.0 / 10.0, 1.0 / 14.0), // ash
];

pub const WX_FALLS: [bool; NUM_WX_KEYS] = [
    false, // cloud
    true,  // rain
    false, // drop
    true,  // snow
    false, // flake
    false, // blow
    false, // fog
    false, // mist
    true,  // storm
    true,  // thunder
    false, // bow
    true,  // dust
    true,  // ash
];

#[inline]
pub const fn wx_is_wet(kind: WeatherKind) -> bool {
    matches!(
        kind,
        WeatherKind::Rain
            | WeatherKind::Drizzle
            | WeatherKind::Downpour
            | WeatherKind::Storm
            | WeatherKind::Thunder
            | WeatherKind::Sunshower
    )
}

#[derive(Clone, Debug)]
pub struct Weather {
    pub mode: WeatherMode,
    pub cur: WxValues,
    pub tgt: WxValues,
    pub wet: f32,
    pub cover: f32,
    pub until: f32,
    pub next: f32,
    pub kind: WeatherKind,
    pub queue: VecDeque<WeatherKind>,
    pub bolt_t: f32,
    pub bolt_az: f32,
    pub next_bolt: f32,
    pub bolt_kind: BoltKind,
    pub bolt_seed: f32,
    pub burst: f32,
    pub burst_v: f32,
    pub gust: f32,
    pub gust_v: f32,
    pub rain_now: f32,
    pub snow_now: f32,
    rng: Mulberry,
}

impl Weather {
    pub fn new(seed: u32) -> Self {
        let mut rng = mulberry(seed);
        let next = 25.0 + rng.next_f32() * 30.0;
        let cur = wx_preset(WeatherKind::Clear);
        Self {
            mode: WeatherMode::Auto,
            cur,
            tgt: cur,
            wet: 0.0,
            cover: 0.0,
            until: 0.0,
            next,
            kind: WeatherKind::Clear,
            queue: VecDeque::new(),
            bolt_t: -9.0,
            bolt_az: 0.0,
            next_bolt: 0.0,
            bolt_kind: BoltKind::Bolt,
            bolt_seed: 0.0,
            burst: 0.5,
            burst_v: 0.0,
            gust: 0.5,
            gust_v: 0.0,
            rain_now: 0.0,
            snow_now: 0.0,
            rng,
        }
    }

    pub fn set(&mut self, kind: WeatherKind, wall: f32, dur: Option<f32>) {
        self.kind = kind;
        self.tgt = wx_preset(kind);
        if matches!(kind, WeatherKind::Thunder | WeatherKind::Storm) {
            self.next_bolt = self.next_bolt.max(wall + 3.0);
        }
        if kind == WeatherKind::Rainbow {
            self.wet = self.wet.max(0.55);
        }
        self.until = match dur {
            Some(d) if d != 0.0 => wall + d,
            _ => f32::INFINITY,
        };
    }

    pub fn auto_pick(
        &mut self,
        theme_w: &[f32; NUM_THEMES],
        tod: Option<&TodState>,
    ) -> VecDeque<WeatherKind> {
        let w = |k: usize| theme_w.get(k).copied().unwrap_or(0.0);
        let morning = tod.is_some_and(|t| t.morning);
        let mut pick = |list: &[(f32, &[WeatherKind])]| -> VecDeque<WeatherKind> {
            let mut tot = 0.0_f32;
            for &(weight, _) in list {
                tot += weight;
            }
            let mut u = self.rng.next_f32() * tot;
            for &(weight, seq) in list {
                u -= weight;
                if u <= 0.0 {
                    return seq.iter().copied().collect();
                }
            }
            list[0].1.iter().copied().collect()
        };

        use WeatherKind::*;
        if w(3) > 0.5 {
            return pick(&[
                (3.0, &[Overcast, LightSnow, Snow]),
                (2.0, &[Snow, Blizzard, Snow, LightSnow]),
                (2.0, &[LightSnow]),
                (2.0, &[Fog]),
                (if morning { 3.0 } else { 1.0 }, &[Mist]),
                (1.0, &[Cloudy]),
            ]);
        }
        if w(4) > 0.5 {
            return pick(&[
                (4.0, &[Ashfall]),
                (2.0, &[Ashfall, Storm]),
                (2.0, &[Thunder]),
                (2.0, &[Fog]),
            ]);
        }
        if w(5) > 0.5 {
            return pick(&[
                (3.0, &[Fog]),
                (2.0, &[Mist]),
                (2.0, &[Drizzle, Rain, Drizzle]),
                (2.0, &[Rainbow]),
                (1.0, &[Cloudy]),
            ]);
        }
        if w(6) > 0.5 {
            return pick(&[
                (4.0, &[Cloudy, Sandstorm]),
                (2.0, &[Sandstorm]),
                (2.0, &[Thunder]),
                (1.0, &[Mist]),
                (1.0, &[Rainbow]),
            ]);
        }
        if w(7) > 0.5 {
            return pick(&[
                (3.0, &[Mist]),
                (2.0, &[LightSnow]),
                (2.0, &[Rainbow]),
                (2.0, &[Sunshower]),
                (1.0, &[Cloudy]),
            ]);
        }
        if w(8) > 0.5 {
            return pick(&[
                (3.0, &[Fog]),
                (2.0, &[Drizzle, Rain, Thunder, Rain]),
                (2.0, &[Mist]),
                (1.0, &[Overcast]),
            ]);
        }
        let summer = w(1) > 0.5;
        pick(&[
            (3.0, &[Cloudy]),
            (3.0, &[Cloudy, Overcast, Drizzle]),
            (3.0, &[Overcast, Rain, Downpour, Rain, Drizzle]),
            (
                if summer { 4.0 } else { 2.0 },
                &[Cloudy, Storm, Thunder, Rain],
            ),
            (2.0, &[Sunshower]),
            (2.0, &[Fog]),
            (if morning { 4.0 } else { 1.0 }, &[Mist]),
            (
                if w(2) > 0.5 { 2.0 } else { 0.3 },
                &[Overcast, Drizzle, Fog],
            ),
            (0.6, &[Overcast, LightSnow]),
        ])
    }

    pub fn spell_len(&mut self, kind: WeatherKind) -> f32 {
        let base = match kind {
            WeatherKind::Cloudy => 60.0,
            WeatherKind::Overcast => 45.0,
            WeatherKind::Drizzle => 40.0,
            WeatherKind::Rain => 45.0,
            WeatherKind::Downpour => 25.0,
            WeatherKind::Sunshower => 30.0,
            WeatherKind::Storm => 35.0,
            WeatherKind::Thunder => 30.0,
            WeatherKind::LightSnow => 45.0,
            WeatherKind::Snow => 55.0,
            WeatherKind::Blizzard => 30.0,
            WeatherKind::Fog => 60.0,
            WeatherKind::Mist => 55.0,
            WeatherKind::Sandstorm => 45.0,
            WeatherKind::Ashfall => 50.0,
            WeatherKind::Rainbow => 35.0,
            WeatherKind::Clear => 40.0,
        };
        base * (0.75 + self.rng.next_f32() * 0.6)
    }

    pub fn step(
        &mut self,
        dt: f32,
        wall: f32,
        theme_w: &[f32; NUM_THEMES],
        tod: Option<&TodState>,
    ) {
        if self.mode == WeatherMode::Auto {
            if self.kind != WeatherKind::Clear && wall > self.until {
                if let Some(k) = self.queue.pop_front() {
                    let dur = self.spell_len(k);
                    self.set(k, wall, Some(dur));
                } else {
                    let day = tod.is_none_or(|t| t.el > 0.0) && (theme_w[4] + theme_w[8]) < 0.5;
                    if wx_is_wet(self.kind) && day && self.rng.next_f32() < 0.55 {
                        let dur = self.spell_len(WeatherKind::Rainbow);
                        self.set(WeatherKind::Rainbow, wall, Some(dur));
                    } else {
                        self.set(WeatherKind::Clear, wall, None);
                        self.next = wall + 45.0 + self.rng.next_f32() * 70.0;
                    }
                }
            } else if self.kind == WeatherKind::Clear && wall > self.next {
                self.queue = self.auto_pick(theme_w, tod);
                if let Some(k) = self.queue.pop_front() {
                    let dur = self.spell_len(k);
                    self.set(k, wall, Some(dur));
                }
            }
        }

        let tc = self.tgt.cloud.max(0.05);
        let ready = smooth(0.45, 0.9, self.cur.cloud / tc);
        for k in 0..NUM_WX_KEYS {
            let cur_v = self.cur.get(k);
            let mut tg = self.tgt.get(k);
            if WX_FALLS[k] && tg > cur_v {
                tg = cur_v + (tg - cur_v) * ready;
            }
            let (up, dn) = WX_RATE[k];
            let rate = if tg > cur_v { up } else { dn };
            let diff = tg - cur_v;
            let next_v = if diff > 0.0 {
                cur_v + diff.min(rate * dt)
            } else if diff < 0.0 {
                cur_v - (-diff).min(rate * dt)
            } else {
                cur_v
            };
            self.cur.set(k, next_v);
        }

        let mut walk = |x: f32, mut v: f32, rate: f32| -> (f32, f32) {
            v += (self.rng.next_f32() - 0.5) * rate * dt * 2.0 - v * dt * 0.6;
            let nx = (x + v * dt).clamp(0.0, 1.0);
            if nx <= 0.0 || nx >= 1.0 {
                v *= -0.5;
            }
            (nx, v)
        };
        let (b, bv) = walk(self.burst, self.burst_v, 0.8);
        self.burst = b;
        self.burst_v = bv;
        let (g, gv) = walk(self.gust, self.gust_v, 1.2);
        self.gust = g;
        self.gust_v = gv;

        let c = self.cur;
        let bk = 0.25 + 0.35 * c.storm + 0.2 * c.drop;
        self.rain_now = c.rain * (1.0 - bk + bk * 2.0 * self.burst);
        self.snow_now = c.snow * (1.0 - 0.3 * c.blow + 0.6 * c.blow * self.burst);

        if c.rain > 0.2 {
            self.wet = (self.wet + dt / 14.0 * c.rain * (0.5 + 0.5 * c.drop)).min(1.0);
        } else {
            self.wet = (self.wet - dt / 70.0 * (1.0 + c.dust)).max(0.0);
        }
        if c.snow > 0.25 {
            self.cover = (self.cover + dt / 40.0 * c.snow * (1.0 + 0.6 * c.blow)).min(0.85);
        } else {
            self.cover = (self.cover - dt / 80.0 * (1.0 - theme_w[3])).max(0.0);
        }
        if c.snow > 0.2 {
            self.wet = (self.wet - dt / 10.0).max(0.0);
        }
        if (c.storm > 0.6 || (c.rain > 0.8 && c.drop > 0.8)) && wall > self.next_bolt {
            let sheet = c.thunder < 0.5 && (c.storm < 0.6 || self.rng.next_f32() < 0.45);
            self.bolt(wall, sheet);
            self.next_bolt = if c.thunder > 0.5 {
                if self.rng.next_f32() < 0.3 {
                    wall + 0.35
                } else {
                    wall + 0.8 + self.rng.next_f32() * 2.2
                }
            } else {
                wall + 4.0 + self.rng.next_f32() * 10.0
            };
        }
    }

    pub fn bolt(&mut self, wall: f32, sheet: bool) {
        self.bolt_t = wall;
        self.bolt_kind = if sheet {
            BoltKind::Sheet
        } else {
            BoltKind::Bolt
        };
        self.bolt_az = (self.rng.next_f32() - 0.5) * if self.cur.thunder > 0.5 { 2.8 } else { 1.6 };
        self.bolt_seed = self.rng.next_f32();
    }

    #[inline]
    pub fn cloud(&self) -> f32 {
        let c = self.cur;
        (c.cloud.max(c.fog * 0.5) * (1.0 - 0.4 * c.bow)).min(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mulberry_matches_js_reference_sequence() {
        let mut r = mulberry(12345 ^ 0x5eed_1234);
        let v0 = r.next_f64();
        let v1 = r.next_f64();
        assert!((0.0..1.0).contains(&v0));
        assert!((0.0..1.0).contains(&v1));
        assert_ne!(v0, v1);

        // Verify exact JS Mulberry32 output for seed = 0:
        // a = 0x6D2B79F5
        // t = imul(a ^ (a >>> 15), 1 | a)
        // t = (t + imul(t ^ (t >>> 7), 61 | t)) ^ t
        // out = (t ^ (t >>> 14)) >>> 0
        let mut r0 = mulberry(0);
        let a: u32 = 0x6D2B_79F5;
        let t1 = (a ^ (a >> 15)).wrapping_mul(1 | a);
        let t2 = t1.wrapping_add((t1 ^ (t1 >> 7)).wrapping_mul(61 | t1)) ^ t1;
        let expected = t2 ^ (t2 >> 14);
        assert_eq!(r0.next_u32(), expected);
    }

    #[test]
    fn terrain_path_stream_and_carve_match_glsl_formulas() {
        let t = Terrain::new(42);

        // Verify path_x, stream_x, stream_w formulas match common.glsl / hm.frag verbatim.
        for &z in &[0.0_f32, 123.4, 512.0, 1024.0, 2789.5, -300.0] {
            let px = 22.0 * (z * (TAU / 1024.0)).sin()
                + 8.0 * (z * (TAU / 256.0) + 1.3).sin()
                + 3.0 * (z * (TAU / 128.0) + 0.4).sin();
            assert!((path_x(z) - px).abs() < 1e-5);

            let sx = px
                + 19.0
                + 5.0 * (z * (TAU / 512.0) + 0.7).sin()
                + 2.5 * (z * (TAU / 128.0) + 2.1).sin();
            assert!((stream_x(z) - sx).abs() < 1e-5);

            let on = smooth(-0.15, 0.25, (z * (TAU / 2048.0) + 0.5).sin() + 0.3);
            let sw = on * (2.0 + 1.0 * (z * (TAU / 1024.0) + 3.0).sin());
            assert!((stream_w(z) - sw).abs() < 1e-5);
        }

        // Verify base_height matches the 3-octave vn_p + path flattening formula and wraps every 4096 m.
        for &(x, z) in &[(0.0_f32, 0.0_f32), (17.5, 412.25), (-64.0, 2048.5)] {
            let wz = wmod(z);
            let h = (t.vn_p(x / 128.0, wz / 128.0, 32, 17, 91) - 0.5) * 18.0
                + (t.vn_p(x / 32.0, wz / 32.0, 128, 101, 33) - 0.5) * 5.0
                + (t.vn_p(x / 16.0, wz / 16.0, 256, 0, 0) - 0.5) * 1.2;
            let expected = h * lerp(0.3, 1.0, smooth(2.0, 30.0, (x - path_x(wz)).abs()));
            assert!((t.base_height(x, z) - expected).abs() < 1e-5);
            assert!((t.base_height(x, z + WRAP) - expected).abs() < 1e-4);
            assert!((t.height(x, z) - t.height(x, z + WRAP)).abs() < 1e-4);
        }

        // Verify carve_one bank & blend behavior.
        assert!((carve_one(10.0, 0.0, 5.0, 1.6, 4.0) - 3.4).abs() < 1e-5);
        assert!((carve_one(10.0, 1.6, 5.0, 1.6, 4.0) - 10.0).abs() < 1e-5);
        assert!(carve_one(10.0, 1.05, 5.0, 1.6, 4.0) >= 5.15 - 1e-5);

        // Verify carve lowers height at stream center when stream_w > 0.05.
        let mut tested_stream = false;
        for i in 0..STRM_N {
            let z = i as f32 * STRM_STEP;
            if stream_w(z) > 0.5 {
                let sx = stream_x(z);
                let bh = t.base_height(sx, z);
                let ch = t.carve(bh, sx, wmod(z));
                assert!(ch <= bh + 1e-5);
                tested_stream = true;
                break;
            }
        }
        assert!(tested_stream);
    }

    #[test]
    fn theme_pack_and_species_counts_match_world_js() {
        assert_eq!(SPECIES.len(), 47);
        assert_eq!(SpeciesId::ALL.len(), 47);
        for (i, &name) in SPECIES.iter().enumerate() {
            assert_eq!(SpeciesId::from_name(name).unwrap().index(), i);
            assert_eq!(SpeciesId::from_index(i).unwrap().as_str(), name);
        }
        assert_eq!(THEME_PACK.len(), NUM_THEMES);
        // Verify slot 0.w (grassH) and slot 27 (bloom) for spring (theme 0).
        let spring = THEME_PACK[0];
        assert!((spring[3] - 0.62).abs() < 1e-6);
        assert_eq!(
            spring[25 * 4..25 * 4 + 8],
            [5.0, 1.0, 7.0, 1.0, 9.0, 4.0, 1.0, 22.0]
        );
        assert_eq!(spring[27 * 4..27 * 4 + 4], [1.0, 0.75, 0.25, 0.25]);
    }

    #[test]
    fn zones_tod_and_weather_behave_deterministically() {
        let mut zones = Zones::new(2025, 0.0);
        assert!(zones.list.len() >= 3);
        assert_eq!(zones.list[0].z, -400.0);
        assert!(zones.list[0].th == 0 || zones.list[0].th == 1);
        assert_eq!(zones.list[0].v.mood, 0);

        let w = zones.weights_at(0.0, false, 0.0);
        let sum: f32 = w.iter().sum();
        assert!((sum - 1.0).abs() < 1e-5);

        zones.set_lock(4, 0.0, false, 1000.0);
        let w_mid = zones.weights_at(0.0, false, 1000.0 + ZONE_FADE_MS * 0.68);
        assert!((w_mid.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        zones.step(0.0, 1000.0 + ZONE_FADE_MS);
        let w_done = zones.weights_at(0.0, false, 1000.0 + ZONE_FADE_MS);
        assert!((w_done[4] - 1.0).abs() < 1e-5);

        let noon = tod_sample(1.0);
        assert!((noon.el - 1.0).abs() < 1e-5);
        let mut rw = [0.0_f32; NUM_THEMES];
        rw[8] = 1.0;
        let dark_tod = realm_tod(noon, &rw);
        assert!((dark_tod.az - noon.az).abs() < 1e-5);

        let mut wx = Weather::new(77);
        wx.set(WeatherKind::Rain, 0.0, Some(30.0));
        wx.step(1.0, 1.0, &w_done, Some(&noon));
        assert!(wx.cur.cloud > 0.04);
        assert!(wx.cloud() >= 0.0 && wx.cloud() <= 1.0);
    }
}
