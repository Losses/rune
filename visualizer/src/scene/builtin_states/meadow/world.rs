//! World generation, terrain, water carving, themes, species, zones, time-of-day,
//! and weather simulation for Meadow.

#![allow(dead_code)]

use std::f32::consts::TAU;
use std::sync::LazyLock;

pub const WRAP: f32 = 4096.0;
pub const LAKE_CELL: f32 = 256.0;
pub const NLAKE: usize = 16;
pub const STRM_N: usize = 256;
pub const STRM_STEP: f32 = 16.0;
pub const POOL_H: f32 = -6.0;
pub const ZONE_HALF: f32 = 35.0;
pub const ZONE_FADE_MS: f32 = 7500.0;
pub const NSLOT: usize = 28;
pub const NUM_THEMES: usize = 9;
pub const PACK_VEC4S: usize = 168;

/// Deterministic Mulberry32 PRNG.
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
        let mut t = self.state;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        t ^ (t >> 14)
    }

    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u32() as f64 / 4_294_967_296.0) as f32
    }

    #[inline]
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

#[inline]
pub const fn mulberry(seed: u32) -> Mulberry {
    Mulberry::new(seed)
}

#[inline]
pub fn smooth(a: f32, b: f32, x: f32) -> f32 {
    if (b - a).abs() < 1e-6 {
        return if x >= b { 1.0 } else { 0.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn wmod(z: f32) -> f32 {
    z.rem_euclid(WRAP)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

#[inline]
fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
        lerp(a[3], b[3], t),
    ]
}

/// Periodic meandering path X coordinate along Z.
#[inline]
pub fn path_x(z: f32) -> f32 {
    let t = wmod(z) * (TAU / WRAP);
    7.5 * (t * 4.0).sin() + 4.2 * (t * 9.0 + 1.1).sin() + 1.8 * (t * 17.0 + 2.4).sin()
}

/// Periodic meandering stream X coordinate along Z.
#[inline]
pub fn stream_x(z: f32) -> f32 {
    let t = wmod(z) * (TAU / WRAP);
    19.0 + 11.0 * (t * 3.0 + 0.7).sin() + 5.5 * (t * 7.0 + 2.1).cos()
}

/// Periodic stream half-width along Z.
#[inline]
pub fn stream_w(z: f32) -> f32 {
    let t = wmod(z) * (TAU / WRAP);
    2.8 + 1.1 * (t * 5.0 + 0.4).sin() + 0.6 * (t * 11.0 + 1.9).cos()
}

/// Carve a single water body depression into terrain height `h`.
#[inline]
pub fn carve_one(h: f32, rn: f32, lv: f32, dep: f32, bank: f32) -> f32 {
    if rn >= bank {
        return h;
    }
    let bed = lv - dep;
    if rn <= 0.0 {
        return bed.min(h);
    }
    let t = smooth(0.0, bank, rn);
    (bed + (h - bed) * t).min(h)
}

#[derive(Clone, Copy, Debug)]
pub struct Lake {
    pub x: f32,
    pub z: f32,
    pub rx: f32,
    pub rz: f32,
    pub ang: f32,
    pub level: f32,
    pub depth: f32,
}

#[derive(Clone, Debug)]
pub struct Terrain {
    pub seed: u32,
    pub noise: Vec<u8>,
    pub lakes: Vec<Lake>,
    pub strm_x: Vec<f32>,
    pub strm_w: Vec<f32>,
    pub strm_lv: Vec<f32>,
}

impl Terrain {
    pub fn new(seed: u32) -> Self {
        let mut rng = mulberry(seed ^ 0x9E37_79B9);
        let mut noise = vec![0u8; 65_536];
        for b in &mut noise {
            *b = (rng.next_u32() >> 24) as u8;
        }
        let mut t = Self {
            seed,
            noise,
            lakes: Vec::with_capacity(NLAKE),
            strm_x: Vec::with_capacity(STRM_N),
            strm_w: Vec::with_capacity(STRM_N),
            strm_lv: Vec::with_capacity(STRM_N),
        };
        t.make_water(seed);
        t
    }

    pub fn make_water(&mut self, seed: u32) {
        self.lakes.clear();
        self.strm_x.clear();
        self.strm_w.clear();
        self.strm_lv.clear();

        let mut rng = mulberry(seed ^ 0x517C_C1B7);
        for i in 0..STRM_N {
            let z = i as f32 * STRM_STEP;
            self.strm_x.push(stream_x(z));
            self.strm_w.push(stream_w(z));
            let base = self.base_height(stream_x(z), z);
            self.strm_lv.push(base - 0.55);
        }

        // Smooth stream levels cyclically so water flows without spikes.
        let mut smoothed = self.strm_lv.clone();
        for _ in 0..4 {
            for (i, dst) in smoothed.iter_mut().enumerate().take(STRM_N) {
                let prev = self.strm_lv[(i + STRM_N - 1) % STRM_N];
                let curr = self.strm_lv[i];
                let next = self.strm_lv[(i + 1) % STRM_N];
                *dst = prev * 0.25 + curr * 0.5 + next * 0.25;
            }
            self.strm_lv.copy_from_slice(&smoothed);
        }

        for i in 0..NLAKE {
            let z_cell = i as f32 * LAKE_CELL;
            let z = z_cell + rng.range(36.0, LAKE_CELL - 36.0);
            let side = if rng.next_f32() < 0.5 { -1.0 } else { 1.0 };
            let x = path_x(z) + side * rng.range(18.0, 52.0);
            let rx = rng.range(14.0, 30.0);
            let rz = rng.range(16.0, 34.0);
            let ang = rng.range(0.0, TAU);
            let level = self.base_height(x, z) - 0.45;
            let depth = rng.range(1.6, 3.2);
            self.lakes.push(Lake {
                x,
                z,
                rx,
                rz,
                ang,
                level,
                depth,
            });
        }
    }

    #[inline]
    fn sample_noise(&self, ix: i32, iz: i32) -> f32 {
        let x = ix.rem_euclid(256) as usize;
        let z = iz.rem_euclid(256) as usize;
        self.noise[(z << 8) | x] as f32 / 255.0
    }

    fn vnoise(&self, x: f32, z: f32) -> f32 {
        let fx = x.floor();
        let fz = z.floor();
        let ix = fx as i32;
        let iz = fz as i32;
        let tx = x - fx;
        let tz = z - fz;
        let ux = tx * tx * (3.0 - 2.0 * tx);
        let uz = tz * tz * (3.0 - 2.0 * tz);
        let a = self.sample_noise(ix, iz);
        let b = self.sample_noise(ix + 1, iz);
        let c = self.sample_noise(ix, iz + 1);
        let d = self.sample_noise(ix + 1, iz + 1);
        lerp(lerp(a, b, ux), lerp(c, d, ux), uz)
    }

    pub fn base_height(&self, x: f32, z: f32) -> f32 {
        let wz = wmod(z);
        // Scale z so 4096.0 maps cleanly into 256-cell periodic noise.
        let nz = wz * (256.0 / WRAP);
        let nx = x * (256.0 / WRAP);
        let n1 = self.vnoise(nx * 1.0, nz * 1.0) * 2.0 - 1.0;
        let n2 = self.vnoise(nx * 2.0 + 37.3, nz * 2.0 + 19.7) * 2.0 - 1.0;
        let n3 = self.vnoise(nx * 4.0 + 91.1, nz * 4.0 + 63.4) * 2.0 - 1.0;

        let px = path_x(wz);
        let dp = (x - px).abs();
        let path_flat = smooth(1.6, 12.0, dp);
        let hill_amp = 1.6 + 6.4 * path_flat;
        let raw = n1 * hill_amp + n2 * (0.9 * path_flat + 0.25) + n3 * 0.32;
        raw.max(POOL_H + 0.5)
    }

    pub fn stream_level(&self, z: f32) -> f32 {
        let wz = wmod(z);
        let f = wz / STRM_STEP;
        let i0 = (f.floor() as usize) % STRM_N;
        let i1 = (i0 + 1) % STRM_N;
        let frac = f - f.floor();
        lerp(self.strm_lv[i0], self.strm_lv[i1], frac)
    }

    /// Returns `(signed_dist, water_level, depth)` for the nearest water body.
    pub fn water_rn(&self, x: f32, z: f32) -> (f32, f32, f32) {
        let wz = wmod(z);
        let sx = stream_x(wz);
        let sw = stream_w(wz);
        let slv = self.stream_level(wz);
        let mut best_rn = (x - sx).abs() - sw;
        let mut best_lv = slv;
        let mut best_dep = 1.35;

        for lake in &self.lakes {
            let mut dz = wz - lake.z;
            if dz > WRAP * 0.5 {
                dz -= WRAP;
            } else if dz < -WRAP * 0.5 {
                dz += WRAP;
            }
            if dz.abs() > lake.rz + 12.0 {
                continue;
            }
            let dx = x - lake.x;
            let (s, c) = lake.ang.sin_cos();
            let lx = dx * c + dz * s;
            let lz = -dx * s + dz * c;
            let q = ((lx / lake.rx).powi(2) + (lz / lake.rz).powi(2)).sqrt();
            let rn = (q - 1.0) * lake.rx.min(lake.rz);
            if rn < best_rn {
                best_rn = rn;
                best_lv = lake.level;
                best_dep = lake.depth;
            }
        }
        (best_rn, best_lv, best_dep)
    }

    pub fn water_uniforms(&self, z: f32) -> [f32; 4] {
        let wz = wmod(z);
        let sx = stream_x(wz);
        let sw = stream_w(wz);
        let slv = self.stream_level(wz);
        [sx, sw, slv, POOL_H]
    }

    pub fn carve(&self, x: f32, z: f32, h: f32) -> f32 {
        let (rn, lv, dep) = self.water_rn(x, z);
        carve_one(h, rn, lv, dep, 6.5)
    }

    pub fn height(&self, x: f32, z: f32) -> f32 {
        let h = self.base_height(x, z);
        self.carve(x, z, h)
    }

    pub fn grove(&self, x: f32, z: f32) -> f32 {
        let wz = wmod(z);
        let dp = (x - path_x(wz)).abs();
        let path_clear = smooth(3.5, 11.0, dp);
        let (rn, _, _) = self.water_rn(x, wz);
        let water_clear = smooth(1.0, 5.5, rn);
        let nz = wz * (256.0 / WRAP);
        let nx = x * (256.0 / WRAP);
        let g = self.vnoise(nx * 2.5 + 11.0, nz * 2.5 + 53.0);
        (smooth(0.32, 0.78, g) * path_clear * water_clear).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub name: &'static str,
    pub grass_lo: [f32; 3],
    pub grass_hi: [f32; 3],
    pub soil: [f32; 3],
    pub path: [f32; 3],
    pub water_shallow: [f32; 3],
    pub water_deep: [f32; 3],
    pub fog: [f32; 3],
    pub sky_zen: [f32; 3],
    pub sky_hor: [f32; 3],
    pub sun: [f32; 3],
    pub amb_sky: [f32; 3],
    pub amb_gnd: [f32; 3],
    pub grass_den: f32,
    pub flower_den: f32,
    pub tree_den: f32,
    pub fog_dens: f32,
    pub water_glow: f32,
    pub snow_cover: f32,
    pub star_vis: f32,
}

pub const THEMES: [Theme; NUM_THEMES] = [
    // 0: Spring
    Theme {
        name: "Spring",
        grass_lo: [0.22, 0.56, 0.24],
        grass_hi: [0.48, 0.80, 0.34],
        soil: [0.34, 0.24, 0.16],
        path: [0.62, 0.54, 0.40],
        water_shallow: [0.24, 0.64, 0.72],
        water_deep: [0.09, 0.28, 0.42],
        fog: [0.76, 0.86, 0.92],
        sky_zen: [0.24, 0.56, 0.92],
        sky_hor: [0.72, 0.86, 0.96],
        sun: [1.00, 0.94, 0.82],
        amb_sky: [0.56, 0.74, 0.94],
        amb_gnd: [0.26, 0.36, 0.22],
        grass_den: 0.95,
        flower_den: 0.95,
        tree_den: 0.72,
        fog_dens: 0.0045,
        water_glow: 0.0,
        snow_cover: 0.0,
        star_vis: 0.3,
    },
    // 1: Summer
    Theme {
        name: "Summer",
        grass_lo: [0.16, 0.46, 0.16],
        grass_hi: [0.38, 0.70, 0.24],
        soil: [0.36, 0.26, 0.17],
        path: [0.68, 0.58, 0.42],
        water_shallow: [0.18, 0.60, 0.70],
        water_deep: [0.06, 0.24, 0.38],
        fog: [0.74, 0.84, 0.90],
        sky_zen: [0.16, 0.48, 0.90],
        sky_hor: [0.66, 0.82, 0.96],
        sun: [1.00, 0.96, 0.84],
        amb_sky: [0.52, 0.72, 0.96],
        amb_gnd: [0.28, 0.34, 0.18],
        grass_den: 1.0,
        flower_den: 0.75,
        tree_den: 0.82,
        fog_dens: 0.0038,
        water_glow: 0.0,
        snow_cover: 0.0,
        star_vis: 0.35,
    },
    // 2: Autumn
    Theme {
        name: "Autumn",
        grass_lo: [0.48, 0.36, 0.16],
        grass_hi: [0.76, 0.52, 0.20],
        soil: [0.32, 0.22, 0.14],
        path: [0.58, 0.46, 0.34],
        water_shallow: [0.26, 0.46, 0.54],
        water_deep: [0.10, 0.20, 0.28],
        fog: [0.82, 0.72, 0.60],
        sky_zen: [0.28, 0.46, 0.76],
        sky_hor: [0.84, 0.72, 0.58],
        sun: [1.00, 0.82, 0.56],
        amb_sky: [0.64, 0.62, 0.72],
        amb_gnd: [0.38, 0.26, 0.16],
        grass_den: 0.85,
        flower_den: 0.35,
        tree_den: 0.80,
        fog_dens: 0.0062,
        water_glow: 0.0,
        snow_cover: 0.0,
        star_vis: 0.4,
    },
    // 3: Winter
    Theme {
        name: "Winter",
        grass_lo: [0.72, 0.78, 0.86],
        grass_hi: [0.92, 0.95, 0.99],
        soil: [0.46, 0.48, 0.54],
        path: [0.68, 0.72, 0.78],
        water_shallow: [0.34, 0.54, 0.68],
        water_deep: [0.12, 0.24, 0.38],
        fog: [0.78, 0.84, 0.92],
        sky_zen: [0.32, 0.48, 0.72],
        sky_hor: [0.78, 0.84, 0.92],
        sun: [0.94, 0.96, 1.00],
        amb_sky: [0.64, 0.74, 0.88],
        amb_gnd: [0.52, 0.56, 0.64],
        grass_den: 0.42,
        flower_den: 0.08,
        tree_den: 0.65,
        fog_dens: 0.0072,
        water_glow: 0.0,
        snow_cover: 1.0,
        star_vis: 0.55,
    },
    // 4: Hell
    Theme {
        name: "Hell",
        grass_lo: [0.22, 0.07, 0.06],
        grass_hi: [0.48, 0.14, 0.08],
        soil: [0.16, 0.06, 0.05],
        path: [0.28, 0.14, 0.10],
        water_shallow: [0.98, 0.42, 0.08],
        water_deep: [0.68, 0.12, 0.04],
        fog: [0.42, 0.14, 0.08],
        sky_zen: [0.18, 0.04, 0.04],
        sky_hor: [0.56, 0.18, 0.08],
        sun: [1.00, 0.46, 0.18],
        amb_sky: [0.48, 0.16, 0.10],
        amb_gnd: [0.42, 0.14, 0.06],
        grass_den: 0.55,
        flower_den: 0.22,
        tree_den: 0.45,
        fog_dens: 0.0085,
        water_glow: 1.0,
        snow_cover: 0.0,
        star_vis: 0.15,
    },
    // 5: Otherworld
    Theme {
        name: "Otherworld",
        grass_lo: [0.18, 0.22, 0.46],
        grass_hi: [0.42, 0.56, 0.88],
        soil: [0.18, 0.14, 0.28],
        path: [0.36, 0.34, 0.52],
        water_shallow: [0.36, 0.82, 0.92],
        water_deep: [0.12, 0.22, 0.54],
        fog: [0.36, 0.30, 0.58],
        sky_zen: [0.12, 0.08, 0.34],
        sky_hor: [0.46, 0.36, 0.72],
        sun: [0.82, 0.88, 1.00],
        amb_sky: [0.44, 0.42, 0.78],
        amb_gnd: [0.22, 0.28, 0.46],
        grass_den: 0.90,
        flower_den: 0.88,
        tree_den: 0.70,
        fog_dens: 0.0068,
        water_glow: 0.65,
        snow_cover: 0.0,
        star_vis: 0.85,
    },
    // 6: Desert
    Theme {
        name: "Desert",
        grass_lo: [0.68, 0.54, 0.30],
        grass_hi: [0.88, 0.74, 0.44],
        soil: [0.64, 0.48, 0.28],
        path: [0.78, 0.66, 0.44],
        water_shallow: [0.24, 0.62, 0.64],
        water_deep: [0.10, 0.32, 0.40],
        fog: [0.88, 0.76, 0.56],
        sky_zen: [0.24, 0.54, 0.86],
        sky_hor: [0.90, 0.80, 0.60],
        sun: [1.00, 0.92, 0.72],
        amb_sky: [0.66, 0.72, 0.84],
        amb_gnd: [0.54, 0.42, 0.24],
        grass_den: 0.24,
        flower_den: 0.18,
        tree_den: 0.22,
        fog_dens: 0.0052,
        water_glow: 0.0,
        snow_cover: 0.0,
        star_vis: 0.65,
    },
    // 7: Heaven
    Theme {
        name: "Heaven",
        grass_lo: [0.54, 0.84, 0.68],
        grass_hi: [0.84, 0.96, 0.88],
        soil: [0.76, 0.74, 0.68],
        path: [0.96, 0.94, 0.86],
        water_shallow: [0.54, 0.88, 0.98],
        water_deep: [0.24, 0.62, 0.86],
        fog: [0.92, 0.94, 0.98],
        sky_zen: [0.46, 0.74, 0.98],
        sky_hor: [0.96, 0.94, 0.98],
        sun: [1.00, 0.98, 0.90],
        amb_sky: [0.82, 0.88, 0.98],
        amb_gnd: [0.68, 0.72, 0.64],
        grass_den: 0.92,
        flower_den: 1.0,
        tree_den: 0.60,
        fog_dens: 0.0040,
        water_glow: 0.35,
        snow_cover: 0.0,
        star_vis: 0.5,
    },
    // 8: Dark
    Theme {
        name: "Dark",
        grass_lo: [0.06, 0.08, 0.12],
        grass_hi: [0.14, 0.18, 0.26],
        soil: [0.08, 0.07, 0.10],
        path: [0.16, 0.16, 0.22],
        water_shallow: [0.12, 0.18, 0.28],
        water_deep: [0.04, 0.06, 0.12],
        fog: [0.08, 0.09, 0.14],
        sky_zen: [0.02, 0.03, 0.06],
        sky_hor: [0.10, 0.11, 0.18],
        sun: [0.48, 0.54, 0.72],
        amb_sky: [0.14, 0.16, 0.24],
        amb_gnd: [0.08, 0.08, 0.12],
        grass_den: 0.68,
        flower_den: 0.28,
        tree_den: 0.76,
        fog_dens: 0.0110,
        water_glow: 0.2,
        snow_cover: 0.0,
        star_vis: 1.0,
    },
];

pub type FlowerPalette = [[f32; 3]; 4];

pub const THEME_FLOWERS: [FlowerPalette; NUM_THEMES] = [
    // Spring
    [
        [0.98, 0.84, 0.90],
        [0.98, 0.92, 0.42],
        [0.74, 0.86, 0.98],
        [0.98, 0.98, 0.96],
    ],
    // Summer
    [
        [0.98, 0.42, 0.34],
        [0.98, 0.84, 0.24],
        [0.48, 0.66, 0.98],
        [0.96, 0.96, 0.92],
    ],
    // Autumn
    [
        [0.92, 0.46, 0.18],
        [0.84, 0.24, 0.16],
        [0.94, 0.74, 0.24],
        [0.72, 0.44, 0.56],
    ],
    // Winter
    [
        [0.86, 0.92, 0.98],
        [0.70, 0.84, 0.96],
        [0.96, 0.98, 1.00],
        [0.62, 0.74, 0.88],
    ],
    // Hell
    [
        [0.98, 0.36, 0.10],
        [0.88, 0.14, 0.08],
        [0.98, 0.68, 0.16],
        [0.44, 0.10, 0.12],
    ],
    // Otherworld
    [
        [0.48, 0.96, 0.88],
        [0.84, 0.48, 0.98],
        [0.42, 0.68, 0.98],
        [0.98, 0.86, 0.52],
    ],
    // Desert
    [
        [0.98, 0.78, 0.24],
        [0.92, 0.44, 0.22],
        [0.96, 0.90, 0.72],
        [0.76, 0.84, 0.46],
    ],
    // Heaven
    [
        [1.00, 0.98, 0.88],
        [0.96, 0.84, 0.94],
        [0.78, 0.92, 1.00],
        [0.98, 0.92, 0.64],
    ],
    // Dark
    [
        [0.36, 0.44, 0.72],
        [0.54, 0.36, 0.68],
        [0.24, 0.56, 0.62],
        [0.72, 0.76, 0.88],
    ],
];

#[derive(Clone, Copy, Debug)]
pub struct Species {
    pub id: u8,
    pub shape: u8,
    pub height: f32,
    pub radius: f32,
    pub trunk_col: [f32; 3],
    pub leaf_col: [f32; 3],
    pub leaf_hi: [f32; 3],
    pub sway: f32,
}

#[allow(clippy::too_many_arguments)]
const fn sp(
    id: u8,
    shape: u8,
    height: f32,
    radius: f32,
    trunk_col: [f32; 3],
    leaf_col: [f32; 3],
    leaf_hi: [f32; 3],
    sway: f32,
) -> Species {
    Species {
        id,
        shape,
        height,
        radius,
        trunk_col,
        leaf_col,
        leaf_hi,
        sway,
    }
}

/// All 47 botanical/realm species.
pub const SPECIES: [Species; 47] = [
    sp(
        0,
        0,
        7.2,
        3.1,
        [0.36, 0.24, 0.16],
        [0.96, 0.72, 0.80],
        [0.99, 0.86, 0.92],
        0.9,
    ),
    sp(
        1,
        0,
        6.4,
        2.8,
        [0.34, 0.23, 0.15],
        [0.98, 0.88, 0.92],
        [1.00, 0.96, 0.98],
        0.85,
    ),
    sp(
        2,
        1,
        9.0,
        3.4,
        [0.38, 0.26, 0.16],
        [0.28, 0.66, 0.26],
        [0.48, 0.84, 0.36],
        0.75,
    ),
    sp(
        3,
        1,
        8.2,
        3.0,
        [0.84, 0.82, 0.78],
        [0.36, 0.74, 0.30],
        [0.58, 0.88, 0.42],
        0.95,
    ),
    sp(
        4,
        2,
        7.6,
        3.5,
        [0.34, 0.24, 0.16],
        [0.32, 0.70, 0.34],
        [0.52, 0.86, 0.46],
        1.15,
    ),
    sp(
        5,
        0,
        6.0,
        2.5,
        [0.38, 0.26, 0.18],
        [0.94, 0.78, 0.86],
        [0.98, 0.90, 0.94],
        0.8,
    ),
    sp(
        6,
        1,
        10.5,
        4.0,
        [0.32, 0.22, 0.14],
        [0.18, 0.50, 0.18],
        [0.34, 0.68, 0.26],
        0.65,
    ),
    sp(
        7,
        3,
        12.0,
        2.6,
        [0.30, 0.20, 0.13],
        [0.14, 0.42, 0.20],
        [0.26, 0.58, 0.28],
        0.55,
    ),
    sp(
        8,
        2,
        8.8,
        3.8,
        [0.35, 0.24, 0.15],
        [0.24, 0.58, 0.22],
        [0.42, 0.74, 0.32],
        1.05,
    ),
    sp(
        9,
        1,
        9.4,
        3.6,
        [0.36, 0.25, 0.17],
        [0.22, 0.54, 0.24],
        [0.38, 0.72, 0.34],
        0.75,
    ),
    sp(
        10,
        4,
        11.2,
        2.2,
        [0.28, 0.19, 0.12],
        [0.16, 0.46, 0.22],
        [0.28, 0.62, 0.30],
        0.6,
    ),
    sp(
        11,
        0,
        7.8,
        3.2,
        [0.34, 0.24, 0.16],
        [0.88, 0.34, 0.14],
        [0.98, 0.56, 0.22],
        0.8,
    ),
    sp(
        12,
        1,
        8.6,
        3.3,
        [0.36, 0.25, 0.16],
        [0.92, 0.68, 0.16],
        [0.98, 0.84, 0.32],
        0.85,
    ),
    sp(
        13,
        1,
        8.0,
        3.0,
        [0.82, 0.80, 0.76],
        [0.90, 0.54, 0.16],
        [0.98, 0.74, 0.28],
        0.95,
    ),
    sp(
        14,
        0,
        7.4,
        3.1,
        [0.32, 0.22, 0.15],
        [0.76, 0.22, 0.14],
        [0.92, 0.38, 0.20],
        0.75,
    ),
    sp(
        15,
        2,
        8.2,
        3.5,
        [0.34, 0.24, 0.16],
        [0.68, 0.42, 0.16],
        [0.86, 0.60, 0.24],
        1.0,
    ),
    sp(
        16,
        3,
        11.5,
        2.5,
        [0.26, 0.18, 0.14],
        [0.16, 0.34, 0.26],
        [0.82, 0.88, 0.96],
        0.45,
    ),
    sp(
        17,
        3,
        10.2,
        2.3,
        [0.28, 0.20, 0.15],
        [0.20, 0.38, 0.30],
        [0.88, 0.92, 0.98],
        0.5,
    ),
    sp(
        18,
        1,
        7.4,
        2.6,
        [0.76, 0.78, 0.84],
        [0.68, 0.76, 0.86],
        [0.92, 0.96, 1.00],
        0.65,
    ),
    sp(
        19,
        5,
        6.8,
        2.4,
        [0.32, 0.30, 0.34],
        [0.62, 0.68, 0.76],
        [0.86, 0.90, 0.98],
        0.35,
    ),
    sp(
        20,
        4,
        12.4,
        2.4,
        [0.24, 0.18, 0.14],
        [0.14, 0.30, 0.24],
        [0.78, 0.86, 0.94],
        0.4,
    ),
    sp(
        21,
        5,
        7.5,
        2.2,
        [0.16, 0.08, 0.08],
        [0.36, 0.12, 0.08],
        [0.84, 0.32, 0.12],
        0.3,
    ),
    sp(
        22,
        5,
        9.2,
        2.8,
        [0.14, 0.06, 0.06],
        [0.24, 0.08, 0.08],
        [0.94, 0.42, 0.10],
        0.25,
    ),
    sp(
        23,
        6,
        6.4,
        2.0,
        [0.22, 0.10, 0.08],
        [0.92, 0.34, 0.08],
        [1.00, 0.68, 0.22],
        0.4,
    ),
    sp(
        24,
        5,
        8.0,
        2.5,
        [0.18, 0.08, 0.06],
        [0.46, 0.14, 0.08],
        [0.96, 0.48, 0.14],
        0.35,
    ),
    sp(
        25,
        6,
        5.8,
        1.8,
        [0.20, 0.09, 0.08],
        [0.72, 0.18, 0.08],
        [0.98, 0.54, 0.18],
        0.45,
    ),
    sp(
        26,
        6,
        8.6,
        2.8,
        [0.24, 0.18, 0.38],
        [0.34, 0.68, 0.92],
        [0.58, 0.96, 0.94],
        0.85,
    ),
    sp(
        27,
        0,
        7.8,
        3.0,
        [0.28, 0.22, 0.44],
        [0.64, 0.36, 0.88],
        [0.86, 0.58, 0.98],
        0.95,
    ),
    sp(
        28,
        2,
        9.4,
        3.4,
        [0.22, 0.18, 0.36],
        [0.28, 0.82, 0.76],
        [0.56, 0.98, 0.92],
        1.1,
    ),
    sp(
        29,
        6,
        6.2,
        2.2,
        [0.30, 0.24, 0.48],
        [0.46, 0.56, 0.96],
        [0.76, 0.84, 1.00],
        0.7,
    ),
    sp(
        30,
        1,
        10.2,
        3.6,
        [0.20, 0.16, 0.34],
        [0.32, 0.44, 0.84],
        [0.54, 0.74, 0.98],
        0.8,
    ),
    sp(
        31,
        7,
        5.4,
        1.2,
        [0.28, 0.48, 0.24],
        [0.34, 0.56, 0.28],
        [0.48, 0.72, 0.36],
        0.15,
    ),
    sp(
        32,
        7,
        4.2,
        1.0,
        [0.32, 0.52, 0.26],
        [0.38, 0.60, 0.30],
        [0.54, 0.76, 0.38],
        0.12,
    ),
    sp(
        33,
        8,
        8.4,
        2.8,
        [0.52, 0.38, 0.24],
        [0.36, 0.58, 0.24],
        [0.52, 0.74, 0.34],
        1.1,
    ),
    sp(
        34,
        8,
        7.2,
        2.4,
        [0.56, 0.42, 0.28],
        [0.42, 0.62, 0.26],
        [0.60, 0.78, 0.36],
        1.2,
    ),
    sp(
        35,
        5,
        5.0,
        2.2,
        [0.48, 0.36, 0.22],
        [0.54, 0.46, 0.24],
        [0.72, 0.64, 0.34],
        0.5,
    ),
    sp(
        36,
        0,
        9.6,
        3.6,
        [0.84, 0.82, 0.76],
        [0.96, 0.94, 0.82],
        [1.00, 0.99, 0.94],
        0.8,
    ),
    sp(
        37,
        1,
        8.8,
        3.2,
        [0.86, 0.84, 0.78],
        [0.82, 0.94, 0.86],
        [0.96, 1.00, 0.96],
        0.85,
    ),
    sp(
        38,
        2,
        10.4,
        3.8,
        [0.82, 0.80, 0.74],
        [0.88, 0.92, 0.98],
        [0.98, 0.99, 1.00],
        1.05,
    ),
    sp(
        39,
        0,
        7.6,
        2.9,
        [0.88, 0.85, 0.78],
        [0.98, 0.88, 0.92],
        [1.00, 0.96, 0.98],
        0.9,
    ),
    sp(
        40,
        4,
        11.0,
        2.6,
        [0.80, 0.78, 0.72],
        [0.92, 0.88, 0.72],
        [1.00, 0.96, 0.86],
        0.7,
    ),
    sp(
        41,
        5,
        8.8,
        2.8,
        [0.10, 0.09, 0.12],
        [0.14, 0.16, 0.22],
        [0.24, 0.28, 0.38],
        0.55,
    ),
    sp(
        42,
        2,
        9.8,
        3.4,
        [0.08, 0.08, 0.11],
        [0.12, 0.14, 0.20],
        [0.22, 0.26, 0.36],
        0.85,
    ),
    sp(
        43,
        3,
        11.6,
        2.4,
        [0.09, 0.08, 0.11],
        [0.10, 0.14, 0.18],
        [0.18, 0.24, 0.32],
        0.45,
    ),
    sp(
        44,
        5,
        7.4,
        2.2,
        [0.12, 0.10, 0.14],
        [0.18, 0.16, 0.26],
        [0.32, 0.28, 0.44],
        0.35,
    ),
    sp(
        45,
        6,
        6.8,
        2.0,
        [0.11, 0.10, 0.14],
        [0.22, 0.26, 0.42],
        [0.38, 0.46, 0.68],
        0.5,
    ),
    sp(
        46,
        1,
        8.2,
        2.9,
        [0.10, 0.09, 0.13],
        [0.16, 0.18, 0.26],
        [0.28, 0.32, 0.44],
        0.65,
    ),
];

pub const THEME_SPECIES: [&[usize]; NUM_THEMES] = [
    &[0, 1, 2, 3, 4, 5],       // Spring
    &[6, 7, 8, 9, 10, 2],      // Summer
    &[11, 12, 13, 14, 15],     // Autumn
    &[16, 17, 18, 19, 20],     // Winter
    &[21, 22, 23, 24, 25],     // Hell
    &[26, 27, 28, 29, 30],     // Otherworld
    &[31, 32, 33, 34, 35],     // Desert
    &[36, 37, 38, 39, 40],     // Heaven
    &[41, 42, 43, 44, 45, 46], // Dark
];

#[derive(Clone, Copy, Debug)]
pub struct ShrubPalette {
    pub col_a: [f32; 3],
    pub col_b: [f32; 3],
    pub density: f32,
    pub scale: f32,
}

pub const THEME_SHRUBS: [ShrubPalette; NUM_THEMES] = [
    ShrubPalette {
        col_a: [0.24, 0.62, 0.26],
        col_b: [0.94, 0.72, 0.80],
        density: 0.75,
        scale: 1.0,
    },
    ShrubPalette {
        col_a: [0.16, 0.50, 0.18],
        col_b: [0.34, 0.66, 0.24],
        density: 0.85,
        scale: 1.1,
    },
    ShrubPalette {
        col_a: [0.76, 0.38, 0.14],
        col_b: [0.88, 0.62, 0.18],
        density: 0.70,
        scale: 1.0,
    },
    ShrubPalette {
        col_a: [0.24, 0.38, 0.32],
        col_b: [0.84, 0.90, 0.96],
        density: 0.45,
        scale: 0.9,
    },
    ShrubPalette {
        col_a: [0.32, 0.10, 0.08],
        col_b: [0.88, 0.28, 0.08],
        density: 0.40,
        scale: 0.95,
    },
    ShrubPalette {
        col_a: [0.26, 0.52, 0.78],
        col_b: [0.58, 0.38, 0.86],
        density: 0.72,
        scale: 1.05,
    },
    ShrubPalette {
        col_a: [0.48, 0.54, 0.26],
        col_b: [0.64, 0.56, 0.32],
        density: 0.30,
        scale: 0.85,
    },
    ShrubPalette {
        col_a: [0.68, 0.90, 0.78],
        col_b: [0.98, 0.94, 0.84],
        density: 0.68,
        scale: 1.0,
    },
    ShrubPalette {
        col_a: [0.12, 0.14, 0.20],
        col_b: [0.24, 0.26, 0.38],
        density: 0.55,
        scale: 1.0,
    },
];

#[derive(Clone, Copy, Debug)]
pub struct RockPalette {
    pub col_a: [f32; 3],
    pub col_b: [f32; 3],
    pub moss: [f32; 3],
    pub moss_amt: f32,
}

pub const THEME_ROCKS: [RockPalette; NUM_THEMES] = [
    RockPalette {
        col_a: [0.48, 0.50, 0.52],
        col_b: [0.62, 0.64, 0.62],
        moss: [0.26, 0.58, 0.24],
        moss_amt: 0.55,
    },
    RockPalette {
        col_a: [0.46, 0.48, 0.48],
        col_b: [0.60, 0.60, 0.58],
        moss: [0.20, 0.48, 0.18],
        moss_amt: 0.60,
    },
    RockPalette {
        col_a: [0.46, 0.42, 0.40],
        col_b: [0.58, 0.54, 0.48],
        moss: [0.48, 0.42, 0.18],
        moss_amt: 0.40,
    },
    RockPalette {
        col_a: [0.44, 0.48, 0.54],
        col_b: [0.64, 0.68, 0.74],
        moss: [0.88, 0.92, 0.98],
        moss_amt: 0.75,
    },
    RockPalette {
        col_a: [0.18, 0.12, 0.12],
        col_b: [0.32, 0.16, 0.12],
        moss: [0.96, 0.36, 0.08],
        moss_amt: 0.45,
    },
    RockPalette {
        col_a: [0.24, 0.22, 0.38],
        col_b: [0.38, 0.36, 0.58],
        moss: [0.38, 0.88, 0.84],
        moss_amt: 0.50,
    },
    RockPalette {
        col_a: [0.66, 0.52, 0.34],
        col_b: [0.78, 0.64, 0.42],
        moss: [0.72, 0.60, 0.38],
        moss_amt: 0.15,
    },
    RockPalette {
        col_a: [0.78, 0.80, 0.84],
        col_b: [0.94, 0.94, 0.96],
        moss: [0.64, 0.88, 0.74],
        moss_amt: 0.40,
    },
    RockPalette {
        col_a: [0.14, 0.15, 0.20],
        col_b: [0.24, 0.25, 0.32],
        moss: [0.18, 0.26, 0.34],
        moss_amt: 0.30,
    },
];

pub const ROCK_DENSITY: [f32; NUM_THEMES] = [0.42, 0.38, 0.48, 0.55, 0.78, 0.52, 0.65, 0.30, 0.62];

/// Pack a single theme into the 28-slot (`NSLOT`) shader theme layout consumed
/// by `P(slot, z3)` in `common.glsl`.
pub fn pack_theme_28(idx: usize) -> [[f32; 4]; NSLOT] {
    let i = idx.min(NUM_THEMES - 1);
    let t = &THEMES[i];
    let fl = &THEME_FLOWERS[i];
    let rk = &THEME_ROCKS[i];
    let sp_list = THEME_SPECIES[i];
    let sp0 = &SPECIES[sp_list[0]];
    let sp1 = &SPECIES[sp_list[1 % sp_list.len()]];
    let sp2 = &SPECIES[sp_list[2 % sp_list.len()]];

    // Per-theme artistic parameters matching common.glsl / ground.frag / tree.frag / blob.frag
    let grass_h = match i {
        0 => 0.72, // Spring
        1 => 0.82, // Summer
        2 => 0.65, // Autumn
        3 => 0.35, // Winter
        4 => 0.14, // Hell
        5 => 0.76, // Otherworld
        6 => 0.12, // Desert
        7 => 0.70, // Heaven
        8 => 0.55, // Dark
        _ => 0.65,
    };
    let bare_amt = match i {
        0 => 0.06,
        1 => 0.05,
        2 => 0.16,
        3 => 0.12,
        4 => 0.85,
        5 => 0.12,
        6 => 0.94,
        7 => 0.04,
        8 => 0.25,
        _ => 0.10,
    };
    let (leaf0_den, leaf1_den, needle_den) = match i {
        3 => (0.04, 0.05, 0.92), // Winter: bare deciduous, full conifers
        4 => (0.18, 0.22, 0.35), // Hell: scorched sparse foliage
        6 => (0.45, 0.50, 0.85), // Desert: palms/cacti
        _ => (0.88, 0.86, 0.92),
    };
    let (crystal_dk, crystal_lt, mana_glow) = match i {
        5 => ([0.24, 0.42, 0.78], [0.46, 0.94, 0.98], 0.90), // Otherworld
        7 => ([0.62, 0.80, 0.96], [0.96, 0.94, 0.76], 0.35), // Heaven
        4 => ([0.58, 0.14, 0.06], [1.00, 0.46, 0.12], 0.0),  // Hell
        _ => ([0.20, 0.32, 0.38], [0.40, 0.62, 0.68], 0.0),
    };
    let (em_rgb, lava_amt) = match i {
        4 => ([1.00, 0.34, 0.06], 0.90), // Hell lava cracks
        5 => ([0.42, 0.92, 0.98], 0.0),  // Otherworld runes color (em.a = 0 so no lava)
        7 => ([1.00, 0.94, 0.72], 0.0),  // Heaven soft glow color
        _ => ([0.95, 0.45, 0.15], 0.0),
    };
    let (grass_glow, rune_amt) = match i {
        5 => (0.35, 0.75), // Otherworld glowing grass tips + ground runes
        7 => (0.18, 0.22), // Heaven faint golden shimmer
        _ => (0.0, 0.0),
    };
    let (fallen_leaves, sand_ripples, pool_enable) = match i {
        0 => (0.20, 0.0, 1.0),
        2 => (0.90, 0.0, 1.0),
        6 => (0.0, 1.0, 0.0),
        _ => (0.0, 0.0, 1.0),
    };
    let (fl_sp_a, fl_sp_b): ([f32; 4], [f32; 4]) = match i {
        0 => ([0.0, 1.0, 2.0, 3.0], [7.0, 10.0, 22.0, 28.0]), // Spring
        1 => ([1.0, 12.0, 26.0, 33.0], [2.0, 3.0, 25.0, 35.0]), // Summer
        2 => ([5.0, 6.0, 18.0, 34.0], [1.0, 33.0, 14.0, 21.0]), // Autumn
        3 => ([9.0, 20.0, 41.0, 45.0], [3.0, 10.0, 35.0, 9.0]), // Winter
        4 => ([14.0, 5.0, 13.0, 43.0], [6.0, 21.0, 14.0, 43.0]), // Hell
        5 => ([16.0, 15.0, 17.0, 4.0], [23.0, 29.0, 30.0, 31.0]), // Otherworld
        6 => ([1.0, 6.0, 26.0, 34.0], [12.0, 33.0, 37.0, 18.0]), // Desert
        7 => ([3.0, 20.0, 41.0, 42.0], [10.0, 24.0, 35.0, 45.0]), // Heaven
        8 => ([13.0, 43.0, 44.0, 17.0], [39.0, 31.0, 29.0, 44.0]), // Dark
        _ => ([0.0, 1.0, 2.0, 3.0], [4.0, 5.0, 6.0, 7.0]),
    };
    let (tree_bloom, fl_sea, fl_scat, tree_fruit) = match i {
        0 => (0.95, 0.85, 0.80, 0.30), // Spring: blossoms + flower seas
        1 => (0.15, 0.70, 0.80, 0.75), // Summer: lush flowers + fruit
        2 => (0.00, 0.25, 0.45, 0.90), // Autumn: fruit + sparse late blooms
        3 => (0.00, 0.00, 0.04, 0.00), // Winter
        4 => (0.00, 0.00, 0.00, 0.00), // Hell
        5 => (0.45, 0.40, 0.55, 0.20), // Otherworld
        6 => (0.00, 0.00, 0.06, 0.00), // Desert
        7 => (0.75, 0.65, 0.60, 0.25), // Heaven
        8 => (0.00, 0.05, 0.12, 0.00), // Dark
        _ => (0.20, 0.40, 0.40, 0.20),
    };

    let mut out = [[0.0f32; 4]; NSLOT];
    let lin = |c: [f32; 3], a: f32| -> [f32; 4] {
        let l = srgb_to_lin3(c);
        [l[0], l[1], l[2], a]
    };
    out[0] = lin(t.grass_lo, grass_h);
    out[1] = lin(t.grass_hi, 0.0);
    out[2] = lin(t.soil, t.snow_cover);
    out[3] = lin(t.path, bare_amt);
    out[4] = lin(sp0.leaf_col, leaf0_den);
    out[5] = lin(sp0.leaf_hi, 0.0);
    out[6] = lin(sp1.leaf_col, leaf1_den);
    out[7] = lin(sp1.leaf_hi, 0.0);
    out[8] = lin(sp2.leaf_col, needle_den);
    out[9] = lin(sp2.leaf_hi, 0.0);
    out[10] = lin(crystal_dk, 0.0);
    out[11] = lin(crystal_lt, mana_glow);
    out[12] = lin(
        [
            sp0.trunk_col[0] * 1.15,
            sp0.trunk_col[1] * 1.15,
            sp0.trunk_col[2] * 1.15,
        ],
        0.0,
    );
    out[13] = lin(
        [
            sp0.trunk_col[0] * 0.65,
            sp0.trunk_col[1] * 0.65,
            sp0.trunk_col[2] * 0.65,
        ],
        0.0,
    );
    out[14] = lin(fl[0], 0.0);
    out[15] = lin(fl[1], 0.0);
    out[16] = lin(em_rgb, lava_amt);
    out[18] = [0.0, grass_glow, rune_amt, 0.0];
    out[22] = lin(rk.col_a, 0.0);
    out[23] = lin(rk.col_b, 0.0);
    out[24] = [fallen_leaves, 0.0, sand_ripples, pool_enable];
    out[25] = fl_sp_a;
    out[26] = fl_sp_b;
    out[27] = [tree_bloom, fl_sea, fl_scat, tree_fruit];
    out
}

/// Convert an sRGB `[0..1]` color to linear space for the GLSL lighting pipeline
/// (`common.glsl`'s `outc()` applies `pow(c, 1/2.2)` on output).
#[inline]
pub fn srgb_to_lin3(c: [f32; 3]) -> [f32; 3] {
    [
        c[0].max(0.0).powf(2.2),
        c[1].max(0.0).powf(2.2),
        c[2].max(0.0).powf(2.2),
    ]
}

/// Pack a single theme replicated across all 3 zones and both transition banks
/// (168 `vec4`s = 672 floats) for the shader `Themes` UBO.
pub fn pack_theme(idx: usize) -> [[f32; 4]; PACK_VEC4S] {
    let base = pack_theme_28(idx);
    let mut out = [[0.0f32; 4]; PACK_VEC4S];
    for zone in 0..6 {
        out[zone * NSLOT..(zone + 1) * NSLOT].copy_from_slice(&base);
    }
    out
}

pub static THEME_PACK_28: LazyLock<[[[f32; 4]; NSLOT]; NUM_THEMES]> =
    LazyLock::new(|| std::array::from_fn(pack_theme_28));

pub static THEME_PACK: LazyLock<[[[f32; 4]; PACK_VEC4S]; NUM_THEMES]> =
    LazyLock::new(|| std::array::from_fn(pack_theme));

#[derive(Clone, Copy, Debug)]
pub struct ZoneVar {
    pub theme: usize,
    pub hue_shift: f32,
    pub flower_scale: f32,
    pub tree_scale: f32,
    pub mist_bias: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct ZoneSlot {
    pub z_start: f32,
    pub z_end: f32,
    pub theme: usize,
    pub var: ZoneVar,
}

#[derive(Clone, Copy, Debug)]
pub struct ZoneShaderView {
    pub b1: f32,
    pub b2: f32,
    pub trans_active: f32,
    pub front_r: f32,
    pub trans_x: f32,
    pub trans_z: f32,
    pub trans_c: [f32; 4],
    pub trans_g: f32,
}

#[derive(Clone, Debug)]
pub struct Zones {
    rng: Mulberry,
    pub slots: Vec<ZoneSlot>,
    pub lock: i32,
    pub fade_ms: f32,
    pub prev_lock: i32,
    pub trans_active: bool,
    pub front_r: f32,
    pub trans_origin: [f32; 2],
    pub trans_c: [f32; 4],
    pub trans_g: f32,
}

impl Zones {
    pub fn new(seed: u32, start_z: f32) -> Self {
        let mut rng = mulberry(seed ^ 0xA24B_AED4);
        let first_theme = (rng.next_u32() as usize) % NUM_THEMES;
        let mut z = Self {
            rng,
            slots: Vec::with_capacity(NSLOT),
            lock: -1,
            fade_ms: 0.0,
            prev_lock: -1,
            trans_active: false,
            front_r: 0.0,
            trans_origin: [path_x(start_z), start_z],
            trans_c: [1.0; 4],
            trans_g: 0.0,
        };
        let var = z.make_var(first_theme);
        let z0 = start_z - 120.0;
        let z1 = z0 + 180.0;
        z.slots.push(ZoneSlot {
            z_start: z0,
            z_end: z1,
            theme: first_theme,
            var,
        });
        z.extend(start_z + 600.0);
        z
    }

    pub fn pick_next(&mut self, prev: usize) -> usize {
        let mut next = (self.rng.next_u32() as usize) % NUM_THEMES;
        if next == prev {
            next = (next + 1 + ((self.rng.next_u32() as usize) % (NUM_THEMES - 1))) % NUM_THEMES;
        }
        next
    }

    pub fn make_var(&mut self, theme: usize) -> ZoneVar {
        ZoneVar {
            theme: theme.min(NUM_THEMES - 1),
            hue_shift: self.rng.range(-0.08, 0.08),
            flower_scale: self.rng.range(0.85, 1.25),
            tree_scale: self.rng.range(0.85, 1.20),
            mist_bias: self.rng.range(-0.1, 0.15),
        }
    }

    pub fn extend(&mut self, up_to_z: f32) {
        while self.slots.last().is_none_or(|s| s.z_end < up_to_z) {
            let (z_start, prev_theme) = match self.slots.last() {
                Some(last) => (last.z_end, last.theme),
                None => (-120.0, 0),
            };
            let theme = self.pick_next(prev_theme);
            let len = self.rng.range(140.0, 240.0);
            let var = self.make_var(theme);
            self.slots.push(ZoneSlot {
                z_start,
                z_end: z_start + len,
                theme,
                var,
            });
            if self.slots.len() > NSLOT {
                self.slots.remove(0);
            }
        }
    }

    pub fn index(&self, z: f32) -> usize {
        for (i, s) in self.slots.iter().enumerate() {
            if z < s.z_end {
                return i;
            }
        }
        self.slots.len().saturating_sub(1)
    }

    pub fn zone_at(&self, z: f32) -> usize {
        if self.lock >= 0 {
            return (self.lock as usize).min(NUM_THEMES - 1);
        }
        self.slots.get(self.index(z)).map_or(0, |s| s.theme)
    }

    pub fn var_at(&self, z: f32) -> &ZoneVar {
        let idx = self.index(z);
        &self.slots[idx].var
    }

    pub fn fade_of(&self, z: f32) -> f32 {
        let idx = self.index(z);
        let s = &self.slots[idx];
        let dist_to_end = (s.z_end - z).max(0.0);
        if dist_to_end < ZONE_HALF {
            1.0 - smooth(0.0, ZONE_HALF, dist_to_end)
        } else {
            0.0
        }
    }

    pub fn weights_at(&self, z: f32) -> [f32; NUM_THEMES] {
        let mut w = [0.0f32; NUM_THEMES];
        if self.lock >= 0 {
            let t = (self.lock as usize).min(NUM_THEMES - 1);
            if self.trans_active && self.prev_lock >= 0 && self.prev_lock != self.lock {
                let pt = (self.prev_lock as usize).min(NUM_THEMES - 1);
                let u = smooth(0.0, 1.0, (self.fade_ms / ZONE_FADE_MS).clamp(0.0, 1.0));
                w[pt] = 1.0 - u;
                w[t] = u;
            } else {
                w[t] = 1.0;
            }
            return w;
        }

        let idx = self.index(z);
        let cur = &self.slots[idx];
        let next_theme = self.slots.get(idx + 1).map_or(cur.theme, |n| n.theme);
        let prev_theme = idx
            .checked_sub(1)
            .and_then(|p| self.slots.get(p))
            .map_or(cur.theme, |p| p.theme);

        let d_end = (cur.z_end - z).max(0.0);
        let d_start = (z - cur.z_start).max(0.0);

        if d_end < ZONE_HALF && next_theme != cur.theme {
            let b = 0.5 * (1.0 - d_end / ZONE_HALF);
            w[cur.theme] += 1.0 - b;
            w[next_theme] += b;
        } else if d_start < ZONE_HALF && prev_theme != cur.theme {
            let b = 0.5 * (1.0 - d_start / ZONE_HALF);
            w[cur.theme] += 1.0 - b;
            w[prev_theme] += b;
        } else {
            w[cur.theme] = 1.0;
        }

        let sum: f32 = w.iter().sum();
        if sum > 1e-6 {
            for v in &mut w {
                *v /= sum;
            }
        } else {
            w[cur.theme] = 1.0;
        }
        w
    }

    pub fn set_lock(&mut self, lock: i32, cam_z: f32) {
        let clamped = if lock < 0 {
            -1
        } else {
            lock.clamp(0, (NUM_THEMES - 1) as i32)
        };
        if clamped != self.lock {
            self.prev_lock = if self.lock >= 0 {
                self.lock
            } else {
                self.zone_at(cam_z) as i32
            };
            self.lock = clamped;
            self.fade_ms = 0.0;
            self.trans_active = clamped >= 0;
            self.front_r = 0.0;
            self.trans_origin = [path_x(cam_z), cam_z];
            let t = if clamped >= 0 {
                clamped as usize
            } else {
                self.zone_at(cam_z)
            };
            let th = &THEMES[t];
            self.trans_c = [th.grass_hi[0], th.grass_hi[1], th.grass_hi[2], 1.0];
            self.trans_g = 1.0;
        }
    }

    pub fn step(&mut self, dt_ms: f32, cam_z: f32) {
        self.extend(cam_z + 600.0);
        if self.trans_active {
            self.fade_ms += dt_ms;
            self.front_r += dt_ms * 0.045;
            let p = (self.fade_ms / ZONE_FADE_MS).clamp(0.0, 1.0);
            self.trans_g = 1.0 - smooth(0.0, 1.0, p);
            if p >= 1.0 {
                self.trans_active = false;
                self.trans_g = 0.0;
            }
        }
    }

    pub fn shader_view(&self, cam_z: f32) -> ZoneShaderView {
        let idx = self.index(cam_z);
        let cur = &self.slots[idx];
        let b1 = cur.z_start - cam_z;
        let b2 = cur.z_end - cam_z;
        ZoneShaderView {
            b1,
            b2,
            trans_active: if self.trans_active { 1.0 } else { 0.0 },
            front_r: self.front_r,
            trans_x: self.trans_origin[0],
            trans_z: self.trans_origin[1],
            trans_c: self.trans_c,
            trans_g: self.trans_g,
        }
    }

    pub fn zone_pack(&self, cam_z: f32) -> [[f32; 4]; PACK_VEC4S] {
        let mut out = [[0.0f32; 4]; PACK_VEC4S];
        if self.lock >= 0 {
            let locked = (self.lock as usize).min(NUM_THEMES - 1);
            let base = &THEME_PACK_28[locked];
            for z in 0..6 {
                out[z * NSLOT..(z + 1) * NSLOT].copy_from_slice(base);
            }
            return out;
        }
        let idx = self.index(cam_z);
        let z0 = self.slots[idx.saturating_sub(1)].theme.min(NUM_THEMES - 1);
        let z1 = self.slots[idx].theme.min(NUM_THEMES - 1);
        let z2 = self.slots[(idx + 1).min(self.slots.len() - 1)]
            .theme
            .min(NUM_THEMES - 1);
        out[0..NSLOT].copy_from_slice(&THEME_PACK_28[z0]);
        out[NSLOT..2 * NSLOT].copy_from_slice(&THEME_PACK_28[z1]);
        out[2 * NSLOT..3 * NSLOT].copy_from_slice(&THEME_PACK_28[z2]);
        // Mirror into uThB for smooth transition fallback
        let (first, second) = out.split_at_mut(3 * NSLOT);
        second.copy_from_slice(first);
        out
    }

    pub fn zone_species(&self, z: f32) -> &'static [usize] {
        THEME_SPECIES[self.zone_at(z)]
    }

    pub fn zone_shrubs(&self, z: f32) -> &'static ShrubPalette {
        &THEME_SHRUBS[self.zone_at(z)]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TodSample {
    pub sun_elev: f32,
    pub sun_azim: f32,
    pub sun_col: [f32; 3],
    pub zen_col: [f32; 3],
    pub hor_col: [f32; 3],
    pub amb_sky: [f32; 3],
    pub amb_gnd: [f32; 3],
    pub fog_col: [f32; 3],
    pub night: f32,
    pub star_vis: f32,
}

/// 4 canonical time-of-day keyframes: 0=Morning, 1=Day, 2=Evening, 3=Night.
pub const TOD: [TodSample; 4] = [
    // 0: Morning
    TodSample {
        sun_elev: 0.28,
        sun_azim: 1.15,
        sun_col: [1.00, 0.78, 0.56],
        zen_col: [0.30, 0.52, 0.86],
        hor_col: [0.96, 0.76, 0.62],
        amb_sky: [0.64, 0.68, 0.84],
        amb_gnd: [0.34, 0.30, 0.24],
        fog_col: [0.90, 0.78, 0.68],
        night: 0.15,
        star_vis: 0.15,
    },
    // 1: Day
    TodSample {
        sun_elev: 0.88,
        sun_azim: 0.45,
        sun_col: [1.00, 0.96, 0.88],
        zen_col: [0.20, 0.52, 0.92],
        hor_col: [0.70, 0.86, 0.98],
        amb_sky: [0.58, 0.76, 0.96],
        amb_gnd: [0.32, 0.36, 0.24],
        fog_col: [0.76, 0.86, 0.94],
        night: 0.0,
        star_vis: 0.0,
    },
    // 2: Evening
    TodSample {
        sun_elev: 0.18,
        sun_azim: -1.10,
        sun_col: [1.00, 0.56, 0.30],
        zen_col: [0.22, 0.26, 0.58],
        hor_col: [0.96, 0.54, 0.38],
        amb_sky: [0.54, 0.44, 0.62],
        amb_gnd: [0.32, 0.22, 0.18],
        fog_col: [0.82, 0.52, 0.44],
        night: 0.35,
        star_vis: 0.35,
    },
    // 3: Night
    TodSample {
        sun_elev: -0.38,
        sun_azim: -2.20,
        sun_col: [0.42, 0.52, 0.76],
        zen_col: [0.03, 0.05, 0.14],
        hor_col: [0.10, 0.14, 0.28],
        amb_sky: [0.14, 0.18, 0.32],
        amb_gnd: [0.07, 0.08, 0.14],
        fog_col: [0.09, 0.12, 0.22],
        night: 1.0,
        star_vis: 1.0,
    },
];

/// Realm TOD overrides for 7: Heaven and 8: Dark.
pub const REALM_TOD: [(usize, TodSample); 2] = [
    (
        7,
        TodSample {
            sun_elev: 0.65,
            sun_azim: 0.30,
            sun_col: [1.00, 0.98, 0.92],
            zen_col: [0.46, 0.74, 0.98],
            hor_col: [0.98, 0.96, 0.99],
            amb_sky: [0.84, 0.90, 1.00],
            amb_gnd: [0.72, 0.76, 0.68],
            fog_col: [0.94, 0.95, 0.99],
            night: 0.0,
            star_vis: 0.35,
        },
    ),
    (
        8,
        TodSample {
            sun_elev: -0.45,
            sun_azim: 2.10,
            sun_col: [0.36, 0.42, 0.64],
            zen_col: [0.02, 0.02, 0.06],
            hor_col: [0.08, 0.09, 0.16],
            amb_sky: [0.10, 0.12, 0.20],
            amb_gnd: [0.05, 0.06, 0.09],
            fog_col: [0.06, 0.07, 0.12],
            night: 0.95,
            star_vis: 1.0,
        },
    ),
];

/// Sample smooth cyclic TOD in `p in [0.0, 4.0)`.
pub fn tod_sample(p: f32) -> TodSample {
    let q = p.rem_euclid(4.0);
    let i0 = (q.floor() as usize) % 4;
    let i1 = (i0 + 1) % 4;
    let t = smooth(0.0, 1.0, q - q.floor());
    let a = &TOD[i0];
    let b = &TOD[i1];
    TodSample {
        sun_elev: lerp(a.sun_elev, b.sun_elev, t),
        sun_azim: lerp(a.sun_azim, b.sun_azim, t),
        sun_col: lerp3(a.sun_col, b.sun_col, t),
        zen_col: lerp3(a.zen_col, b.zen_col, t),
        hor_col: lerp3(a.hor_col, b.hor_col, t),
        amb_sky: lerp3(a.amb_sky, b.amb_sky, t),
        amb_gnd: lerp3(a.amb_gnd, b.amb_gnd, t),
        fog_col: lerp3(a.fog_col, b.fog_col, t),
        night: lerp(a.night, b.night, t),
        star_vis: lerp(a.star_vis, b.star_vis, t),
    }
}

/// Blend Heaven (7) and Dark (8) realm lighting overrides into a base TOD sample.
pub fn realm_tod(base: TodSample, w: &[f32; NUM_THEMES]) -> TodSample {
    let mut out = base;
    for &(idx, ref realm) in &REALM_TOD {
        let amt = w[idx].clamp(0.0, 1.0);
        if amt <= 1e-5 {
            continue;
        }
        out = TodSample {
            sun_elev: lerp(out.sun_elev, realm.sun_elev, amt),
            sun_azim: lerp(out.sun_azim, realm.sun_azim, amt),
            sun_col: lerp3(out.sun_col, realm.sun_col, amt),
            zen_col: lerp3(out.zen_col, realm.zen_col, amt),
            hor_col: lerp3(out.hor_col, realm.hor_col, amt),
            amb_sky: lerp3(out.amb_sky, realm.amb_sky, amt),
            amb_gnd: lerp3(out.amb_gnd, realm.amb_gnd, amt),
            fog_col: lerp3(out.fog_col, realm.fog_col, amt),
            night: lerp(out.night, realm.night, amt),
            star_vis: lerp(out.star_vis, realm.star_vis, amt),
        };
    }
    out
}

/// All 18 weather options matching `scene.toml` (`Auto` + 17 concrete weather kinds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum WeatherKind {
    Auto = 0,
    Clear = 1,
    Cloudy = 2,
    Overcast = 3,
    Drizzle = 4,
    Rain = 5,
    Downpour = 6,
    Sunshower = 7,
    Storm = 8,
    Thunder = 9,
    LightSnow = 10,
    Snow = 11,
    Blizzard = 12,
    Fog = 13,
    Mist = 14,
    Sandstorm = 15,
    Ashfall = 16,
    Rainbow = 17,
}

#[derive(Clone, Copy, Debug)]
pub struct WxRate {
    pub rain: f32,
    pub snow: f32,
    pub cloud: f32,
    pub fog: f32,
    pub wind: f32,
    pub thunder: f32,
    pub rainbow: f32,
    pub ash: f32,
    pub sand: f32,
}

pub const WX_RATE: [WxRate; 18] = [
    // 0: Auto (placeholder)
    WxRate {
        rain: 0.0,
        snow: 0.0,
        cloud: 0.25,
        fog: 0.1,
        wind: 0.3,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 1: Clear
    WxRate {
        rain: 0.0,
        snow: 0.0,
        cloud: 0.12,
        fog: 0.05,
        wind: 0.25,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 2: Cloudy
    WxRate {
        rain: 0.0,
        snow: 0.0,
        cloud: 0.58,
        fog: 0.15,
        wind: 0.35,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 3: Overcast
    WxRate {
        rain: 0.0,
        snow: 0.0,
        cloud: 0.88,
        fog: 0.28,
        wind: 0.40,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 4: Drizzle
    WxRate {
        rain: 0.30,
        snow: 0.0,
        cloud: 0.72,
        fog: 0.32,
        wind: 0.35,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 5: Rain
    WxRate {
        rain: 0.65,
        snow: 0.0,
        cloud: 0.84,
        fog: 0.36,
        wind: 0.55,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 6: Downpour
    WxRate {
        rain: 1.00,
        snow: 0.0,
        cloud: 0.96,
        fog: 0.48,
        wind: 0.75,
        thunder: 0.2,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 7: Sunshower
    WxRate {
        rain: 0.42,
        snow: 0.0,
        cloud: 0.44,
        fog: 0.16,
        wind: 0.35,
        thunder: 0.0,
        rainbow: 0.55,
        ash: 0.0,
        sand: 0.0,
    },
    // 8: Storm
    WxRate {
        rain: 0.90,
        snow: 0.0,
        cloud: 0.98,
        fog: 0.44,
        wind: 0.95,
        thunder: 0.65,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 9: Thunder
    WxRate {
        rain: 0.75,
        snow: 0.0,
        cloud: 0.95,
        fog: 0.40,
        wind: 0.80,
        thunder: 1.00,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 10: LightSnow
    WxRate {
        rain: 0.0,
        snow: 0.32,
        cloud: 0.65,
        fog: 0.28,
        wind: 0.30,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 11: Snow
    WxRate {
        rain: 0.0,
        snow: 0.68,
        cloud: 0.82,
        fog: 0.42,
        wind: 0.48,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 12: Blizzard
    WxRate {
        rain: 0.0,
        snow: 1.00,
        cloud: 0.96,
        fog: 0.78,
        wind: 1.00,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 13: Fog
    WxRate {
        rain: 0.0,
        snow: 0.0,
        cloud: 0.62,
        fog: 0.95,
        wind: 0.15,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 14: Mist
    WxRate {
        rain: 0.0,
        snow: 0.0,
        cloud: 0.42,
        fog: 0.62,
        wind: 0.18,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 0.0,
    },
    // 15: Sandstorm
    WxRate {
        rain: 0.0,
        snow: 0.0,
        cloud: 0.55,
        fog: 0.74,
        wind: 0.95,
        thunder: 0.0,
        rainbow: 0.0,
        ash: 0.0,
        sand: 1.0,
    },
    // 16: Ashfall
    WxRate {
        rain: 0.0,
        snow: 0.0,
        cloud: 0.78,
        fog: 0.52,
        wind: 0.45,
        thunder: 0.15,
        rainbow: 0.0,
        ash: 1.0,
        sand: 0.0,
    },
    // 17: Rainbow
    WxRate {
        rain: 0.15,
        snow: 0.0,
        cloud: 0.32,
        fog: 0.12,
        wind: 0.25,
        thunder: 0.0,
        rainbow: 1.0,
        ash: 0.0,
        sand: 0.0,
    },
];

#[derive(Clone, Debug)]
pub struct Weather {
    rng: Mulberry,
    pub kind: usize,
    pub prev_kind: usize,
    pub spell_t: f32,
    pub spell_dur: f32,
    pub rain: f32,
    pub snow: f32,
    pub cloud_val: f32,
    pub fog: f32,
    pub wind: f32,
    pub wet: f32,
    pub rainbow: f32,
    pub ash: f32,
    pub sand: f32,
    pub bolt_life: f32,
    pub bolt_x: f32,
    pub bolt_z: f32,
    pub bolt_strength: f32,
    pub fog_off: [f32; 2],
}

impl Weather {
    pub fn new(seed: u32) -> Self {
        Self {
            rng: mulberry(seed ^ 0x4B72_E119),
            kind: WeatherKind::Clear as usize,
            prev_kind: WeatherKind::Clear as usize,
            spell_t: 0.0,
            spell_dur: 24.0,
            rain: 0.0,
            snow: 0.0,
            cloud_val: 0.15,
            fog: 0.08,
            wind: 0.25,
            wet: 0.0,
            rainbow: 0.0,
            ash: 0.0,
            sand: 0.0,
            bolt_life: 0.0,
            bolt_x: 0.0,
            bolt_z: 80.0,
            bolt_strength: 0.0,
            fog_off: [0.0, 0.0],
        }
    }

    pub fn auto_pick(&mut self, w: &[f32; NUM_THEMES], _tod: f32) -> usize {
        let mut dom = 0usize;
        for (i, &val) in w.iter().enumerate() {
            if val > w[dom] {
                dom = i;
            }
        }
        let r = self.rng.next_f32();
        match dom {
            3 => {
                // Winter
                if r < 0.35 {
                    WeatherKind::Snow as usize
                } else if r < 0.55 {
                    WeatherKind::LightSnow as usize
                } else if r < 0.72 {
                    WeatherKind::Blizzard as usize
                } else if r < 0.88 {
                    WeatherKind::Fog as usize
                } else {
                    WeatherKind::Clear as usize
                }
            }
            4 => {
                // Hell
                if r < 0.50 {
                    WeatherKind::Ashfall as usize
                } else if r < 0.75 {
                    WeatherKind::Thunder as usize
                } else {
                    WeatherKind::Overcast as usize
                }
            }
            6 => {
                // Desert
                if r < 0.45 {
                    WeatherKind::Sandstorm as usize
                } else if r < 0.80 {
                    WeatherKind::Clear as usize
                } else {
                    WeatherKind::Mist as usize
                }
            }
            0 | 7 => {
                // Spring / Heaven
                if r < 0.35 {
                    WeatherKind::Clear as usize
                } else if r < 0.55 {
                    WeatherKind::Sunshower as usize
                } else if r < 0.72 {
                    WeatherKind::Rainbow as usize
                } else if r < 0.86 {
                    WeatherKind::Drizzle as usize
                } else {
                    WeatherKind::Mist as usize
                }
            }
            _ => {
                // Summer, Autumn, Otherworld, Dark
                if r < 0.30 {
                    WeatherKind::Clear as usize
                } else if r < 0.48 {
                    WeatherKind::Cloudy as usize
                } else if r < 0.64 {
                    WeatherKind::Rain as usize
                } else if r < 0.76 {
                    WeatherKind::Mist as usize
                } else if r < 0.88 {
                    WeatherKind::Storm as usize
                } else {
                    WeatherKind::Fog as usize
                }
            }
        }
    }

    pub fn spell_len(&mut self, kind: usize) -> f32 {
        let base = match kind {
            6 | 8 | 9 | 12 | 15 => 16.0, // intense spells
            7 | 17 => 18.0,              // sunshower / rainbow
            _ => 26.0,
        };
        base + self.rng.range(-4.0, 10.0)
    }

    pub fn step(
        &mut self,
        dt: f32,
        _wall: f32,
        lock_param: i32,
        w: &[f32; NUM_THEMES],
        tod: f32,
        accent_fired: bool,
    ) {
        if lock_param > 0 && (lock_param as usize) < WX_RATE.len() {
            self.kind = lock_param as usize;
        } else {
            self.spell_t += dt;
            if self.spell_t >= self.spell_dur
                || (accent_fired && self.spell_t > 8.0 && self.rng.next_f32() < 0.35)
            {
                self.prev_kind = self.kind;
                self.kind = self.auto_pick(w, tod);
                self.spell_t = 0.0;
                self.spell_dur = self.spell_len(self.kind);
            }
        }

        let target = &WX_RATE[self.kind.min(WX_RATE.len() - 1)];
        let k = (dt * 0.85).clamp(0.0, 1.0);
        self.rain = lerp(self.rain, target.rain, k);
        self.snow = lerp(self.snow, target.snow, k);
        self.cloud_val = lerp(self.cloud_val, target.cloud, k);
        self.fog = lerp(self.fog, target.fog, k);
        self.wind = lerp(self.wind, target.wind, k);
        self.rainbow = lerp(self.rainbow, target.rainbow, k);
        self.ash = lerp(self.ash, target.ash, k);
        self.sand = lerp(self.sand, target.sand, k);

        let wet_target = if target.rain > 0.05 { 1.0 } else { 0.0 };
        let wet_k = if wet_target > self.wet {
            dt * 0.25
        } else {
            dt * 0.08
        };
        self.wet = lerp(self.wet, wet_target, wet_k.clamp(0.0, 1.0));

        self.fog_off[0] = (self.fog_off[0] + dt * (0.4 + self.wind * 1.6)) % 1000.0;
        self.fog_off[1] = (self.fog_off[1] + dt * (0.2 + self.wind * 0.9)) % 1000.0;

        if self.bolt_life > 0.0 {
            self.bolt_life = (self.bolt_life - dt * 3.8).max(0.0);
        } else if target.thunder > 0.0
            && (accent_fired || self.rng.next_f32() < dt * target.thunder * 0.35)
        {
            self.bolt_life = 1.0;
            self.bolt_x = self.rng.range(-45.0, 45.0);
            self.bolt_z = self.rng.range(45.0, 160.0);
            self.bolt_strength = 0.6 + 0.4 * target.thunder;
        }
    }

    pub fn bolt(&self) -> [f32; 4] {
        [self.bolt_life, self.bolt_x, self.bolt_z, self.bolt_strength]
    }

    pub fn cloud(&self) -> f32 {
        self.cloud_val
    }
}
