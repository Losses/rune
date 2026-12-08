//! Procedural infinite isometric world: climate, 9 cultural district styles
//! (Voronoi + fbm noise), roads/avenues, meandering streams, railways/stations,
//! superblock lakes & airports, zoning, parametric building decoders, and a
//! toroidal `256×256` incremental layout cache.

use std::f32::consts::TAU;

use super::palette::*;

// Biomes
pub const B_CITY: u8 = 0;
pub const B_GRASS: u8 = 1;
pub const B_SNOW: u8 = 2;
pub const B_MUD: u8 = 3;
pub const B_SAND: u8 = 4;

// Cell kinds
pub const K_LOT: u8 = 0;
pub const K_ROAD: u8 = 1;
pub const K_WATER: u8 = 2;
pub const K_PARK: u8 = 3;
pub const K_PLAZA: u8 = 4;
pub const K_RAIL: u8 = 5;
pub const K_AIR: u8 = 6;

// Archetypes
pub const A_NONE: u8 = 0;
pub const A_HOUSE: u8 = 1;
pub const A_TOWNHOUSE: u8 = 2;
pub const A_MIDRISE: u8 = 3;
pub const A_TOWER: u8 = 4;
pub const A_SKY: u8 = 5;
pub const A_ROUND: u8 = 6;
pub const A_FACTORY: u8 = 7;
pub const A_SHOP: u8 = 8;
pub const A_CHURCH: u8 = 9;
pub const A_FARM: u8 = 10;
pub const A_CABIN: u8 = 11;
pub const A_ADOBE: u8 = 12;
pub const A_STILT: u8 = 13;
pub const A_TREES: u8 = 14;
pub const A_PARK: u8 = 15;
pub const A_FIELD: u8 = 16;
pub const A_WONDER: u8 = 17;
pub const A_ROAD: u8 = 18;
pub const A_REEDS: u8 = 19;
pub const A_WAREHOUSE: u8 = 20;
pub const A_TANKS: u8 = 21;
pub const A_SCHOOL: u8 = 22;
pub const A_HOSPITAL: u8 = 23;
pub const A_FIRE: u8 = 24;
pub const A_POLICE: u8 = 25;
pub const A_GAS: u8 = 26;
pub const A_MARKET: u8 = 27;
pub const A_TOWNHALL: u8 = 28;
pub const A_CEMETERY: u8 = 29;
pub const A_CHAPEL: u8 = 30;
pub const A_SPORTS: u8 = 31;
pub const A_STADIUM: u8 = 32;
pub const A_PLAYGROUND: u8 = 33;
pub const A_WIND: u8 = 34;
pub const A_SOLAR: u8 = 35;
pub const A_STATION: u8 = 36;
pub const A_RAIL: u8 = 37;
pub const A_SHRINE: u8 = 38;
pub const A_TEMPLE: u8 = 39;
pub const A_MOSQUE: u8 = 40;
pub const A_XTREE: u8 = 41;
pub const A_HUTS: u8 = 42;
pub const A_HOLO: u8 = 43;
pub const A_TERMINAL: u8 = 44;
pub const A_CTOWER: u8 = 45;
pub const A_HANGAR: u8 = 46;
pub const A_AIRSTRIP: u8 = 47;
pub const A_WATER: u8 = 48;
pub const A_PADDY: u8 = 49;
#[allow(dead_code)]
pub const A_POOL: u8 = 50;

// Cultural district styles
pub const ST_MODERN: u8 = 0;
pub const ST_TOKYO: u8 = 1;
pub const ST_JPRURAL: u8 = 2;
pub const ST_CHINA: u8 = 3;
pub const ST_EURO: u8 = 4;
pub const ST_PERSIA: u8 = 5;
pub const ST_XMAS: u8 = 6;
pub const ST_AFRICA: u8 = 7;
pub const ST_CYBER: u8 = 8;

// Categories
pub const CAT_NONE: u8 = 0;
pub const CAT_BUILD: u8 = 1;
pub const CAT_FLORA: u8 = 2;
pub const CAT_WONDER: u8 = 3;

// Zones
pub const ZN_CBD: u8 = 0;
pub const ZN_COM: u8 = 1;
pub const ZN_RESM: u8 = 2;
pub const ZN_RESL: u8 = 3;
pub const ZN_IND: u8 = 4;
pub const ZN_PARK: u8 = 5;
pub const ZN_FARM: u8 = 6;
pub const ZN_WILD: u8 = 7;
pub const ZN_BUF: u8 = 8;

// Wonders
pub const WB_PYRAMID: u8 = 0;
pub const WB_ZIGGURAT: u8 = 1;
pub const WB_DOMEHALL: u8 = 2;
pub const WB_PAGODA: u8 = 3;
pub const WB_LATTICE: u8 = 4;
pub const WB_OBELISK: u8 = 5;
pub const WB_COLOSSEUM: u8 = 6;
pub const WB_NEEDLE: u8 = 7;
pub const WB_CLOCK: u8 = 8;
pub const WB_TEMPLE: u8 = 9;
pub const WB_ONION: u8 = 10;
pub const WB_WHEEL: u8 = 11;
pub const WB_LIGHTHOUSE: u8 = 12;
pub const WB_ARCH: u8 = 13;
pub const WB_COUNT: usize = 14;

// Window & crown styles
pub const W_GRID: u8 = 0;
pub const W_SMALL: u8 = 1;
pub const W_RIBBON: u8 = 2;
pub const W_VERT: u8 = 3;
pub const W_CURTAIN: u8 = 4;
pub const W_ARCH: u8 = 5;
pub const W_BALC: u8 = 6;

pub const C_FLAT: u8 = 0;
pub const C_ANTENNA: u8 = 1;
pub const C_SPIRE: u8 = 2;
pub const C_PYRAMID: u8 = 3;
pub const C_DOME: u8 = 4;
pub const C_STEP: u8 = 5;
pub const C_HELI: u8 = 6;
pub const C_BILL: u8 = 7;
pub const C_TANK: u8 = 8;
pub const C_GARDEN: u8 = 9;

// Roofs
#[allow(dead_code)]
pub const RF_GABLE_S: u8 = 0;
pub const RF_GABLE_T: u8 = 1;
pub const RF_HIP: u8 = 2;
pub const RF_FLAT: u8 = 3;

// Trees
pub const T_ROUND: u8 = 0;
pub const T_CONE: u8 = 1;
pub const T_PALM: u8 = 2;
pub const T_BIRCH: u8 = 3;
pub const T_BUSH: u8 = 4;
pub const T_CACTUS: u8 = 5;
pub const T_WILLOW: u8 = 6;
pub const T_CYPRESS: u8 = 7;
pub const T_ACACIA: u8 = 8;
pub const T_BAOBAB: u8 = 9;
pub const T_BAMBOO: u8 = 10;
pub const T_PINEJ: u8 = 11;
pub const T_XFIR: u8 = 12;
pub const T_NEON: u8 = 13;
pub const T_SAKURA: u8 = 14;
pub const T_GINKGO: u8 = 15;

// Roads & streams constants
const PATS: [i32; 12] = [
    8739, 2115, 4227, 2083, 2323, 8323, 1091, 4355, 1059, 4627, 515, 579,
];
const SALT_RX: u32 = 131;
const SALT_RZ: u32 = 257;
const SSP: f32 = 26.0;
const BAND: f32 = 3.6;
const STYLE_CELL: f32 = 40.0;
pub const RS: i32 = 24;

#[inline]
pub fn fdiv(a: i32, b: i32) -> i32 {
    a.div_euclid(b)
}

#[inline]
pub fn fmodi(a: i32, b: i32) -> i32 {
    a.rem_euclid(b)
}

#[inline]
pub fn pcg(v: u32) -> u32 {
    let s = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let shift = (s >> 28).wrapping_add(4);
    let w = ((s >> shift) ^ s).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

#[inline]
pub fn hsh(x: i32, salt: u32, seed: u32) -> u32 {
    pcg((x as u32) ^ pcg(salt ^ seed))
}

#[inline]
pub fn hsh2(px: i32, py: i32, salt: u32, seed: u32) -> u32 {
    pcg((px as u32).wrapping_mul(0x9E37_79B1) ^ pcg((py as u32) ^ pcg(salt ^ seed)))
}

#[inline]
pub fn u01(h: u32) -> f32 {
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

#[inline]
pub fn r01(px: i32, py: i32, salt: u32, seed: u32) -> f32 {
    u01(hsh2(px, py, salt, seed))
}

#[inline]
pub fn sr(s: u32, k: u32) -> f32 {
    u01(pcg(s ^ k.wrapping_mul(0x9E37_79B9)))
}

#[inline]
pub fn si(s: u32, k: u32, n: usize) -> usize {
    (pcg(s ^ k.wrapping_mul(0x85EB_CA6B)) as usize) % n
}

#[inline]
pub fn ph(px: i32, py: i32, s: u32) -> u32 {
    pcg((px as u32).wrapping_mul(0x27d4_eb2d) ^ pcg((py as u32).wrapping_add(s)))
}

#[inline]
pub fn pr(px: i32, py: i32, s: u32) -> f32 {
    u01(ph(px, py, s))
}

#[inline]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn vnoise(px: f32, py: f32, salt: u32, seed: u32) -> f32 {
    let ix = px.floor();
    let iy = py.floor();
    let fx = px - ix;
    let fy = py - iy;
    let wx = fx * fx * (3.0 - 2.0 * fx);
    let wy = fy * fy * (3.0 - 2.0 * fy);
    let i = ix as i32;
    let j = iy as i32;
    let a = r01(i, j, salt, seed);
    let b = r01(i + 1, j, salt, seed);
    let c = r01(i, j + 1, salt, seed);
    let d = r01(i + 1, j + 1, salt, seed);
    let ab = a + (b - a) * wx;
    let cd = c + (d - c) * wx;
    ab + (cd - ab) * wy
}

pub fn fbm(px: f32, py: f32, salt: u32, seed: u32) -> f32 {
    0.5333 * vnoise(px, py, salt, seed)
        + 0.2667 * vnoise(px * 2.03 + 17.1, py * 2.03 + 17.1, salt + 1, seed)
        + 0.1333 * vnoise(px * 4.11 - 9.3, py * 4.11 - 9.3, salt + 2, seed)
        + 0.0667 * vnoise(px * 8.3 + 3.3, py * 8.3 + 3.3, salt + 3, seed)
}

#[inline]
fn stretch(v: f32) -> f32 {
    ((v - 0.5) * 2.7 + 0.5).clamp(0.0, 1.0)
}

/// Stream query result.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub struct StreamQuery {
    pub sd: f32,
    pub along: f32,
    pub across: f32,
    pub w: f32,
    pub tang_x: f32,
    pub tang_y: f32,
    pub fam: i32,
    pub k: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct WorldConfig {
    pub seed: u32,
    /// `-1` for mixed Voronoi districts, or `0..=8` to force one cultural style.
    pub forced_style: i32,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            seed: 1337,
            forced_style: -1,
        }
    }
}

impl WorldConfig {
    pub fn urb_raw(self, px: f32, py: f32) -> f32 {
        (stretch(fbm(px * 0.021 + 31.7, py * 0.021 - 12.3, 11, self.seed)) * 1.12 + 0.06)
            .clamp(0.0, 1.0)
    }

    pub fn urb_styled(self, u: f32) -> f32 {
        match self.forced_style {
            1 | 8 => u * 0.55 + 0.42,
            2 | 7 => u * 0.55,
            6 => u * 0.55 + 0.12,
            3..=5 => u * 0.85,
            _ => u,
        }
    }

    pub fn climate(self, px: f32, py: f32) -> [f32; 3] {
        let u = self.urb_styled(self.urb_raw(px, py));
        let mut t = stretch(fbm(px * 0.0095 - 7.1, py * 0.0095 + 45.2, 23, self.seed));
        let mut m = stretch(fbm(px * 0.015 + 19.4, py * 0.015 + 3.9, 37, self.seed));
        match self.forced_style {
            6 => t = t.min(0.12),
            7 => {
                t = t.max(0.74);
                m = m.min(0.44);
            }
            5 => {
                t = t.max(0.70);
                m = m.min(0.50);
            }
            1 | 2 => {
                t = t.clamp(0.40, 0.62);
                m = m.max(0.35);
            }
            s if s > 0 && t < 0.30 => t = 0.30 + t * 0.3,
            _ => {}
        }
        [u, t, m]
    }

    pub fn biome_w(c: [f32; 3]) -> [f32; 4] {
        let snow = smoothstep(0.34, 0.22, c[1]);
        let sand = smoothstep(0.66, 0.78, c[1]) * smoothstep(0.62, 0.48, c[2]);
        let mud = smoothstep(0.64, 0.76, c[2]) * (1.0 - snow) * (1.0 - sand);
        let city = smoothstep(0.50, 0.60, c[0]);
        [snow, sand, mud, city]
    }

    pub fn biome_of(c: [f32; 3]) -> u8 {
        let w = Self::biome_w(c);
        if w[0] > 0.5 {
            B_SNOW
        } else if w[1] > 0.5 {
            B_SAND
        } else if w[3] > 0.5 {
            B_CITY
        } else if w[2] > 0.5 {
            B_MUD
        } else {
            B_GRASS
        }
    }

    fn style_seed_pos(self, cx: i32, cz: i32) -> (f32, f32) {
        (
            (cx as f32 + 0.15 + 0.7 * r01(cx, cz, 3101, self.seed)) * STYLE_CELL,
            (cz as f32 + 0.15 + 0.7 * r01(cx, cz, 3102, self.seed)) * STYLE_CELL,
        )
    }

    fn pick_style(cl: [f32; 3], h: f32) -> u8 {
        let [u, t, m] = cl;
        if t < 0.30 {
            return if h < 0.45 {
                ST_XMAS
            } else if h < 0.70 {
                ST_EURO
            } else if h < 0.90 {
                ST_MODERN
            } else {
                ST_CHINA
            };
        }
        if t > 0.62 && m < 0.50 {
            if u < 0.60 {
                return if h < 0.40 {
                    ST_PERSIA
                } else if h < 0.72 {
                    ST_AFRICA
                } else if h < 0.92 {
                    ST_MODERN
                } else {
                    ST_CHINA
                };
            }
            return if h < 0.45 {
                ST_PERSIA
            } else if h < 0.70 {
                ST_MODERN
            } else if h < 0.85 {
                ST_CYBER
            } else {
                ST_TOKYO
            };
        }
        if u > 0.72 {
            return if h < 0.25 {
                ST_TOKYO
            } else if h < 0.45 {
                ST_CYBER
            } else if h < 0.72 {
                ST_MODERN
            } else if h < 0.88 {
                ST_EURO
            } else {
                ST_CHINA
            };
        }
        if u < 0.45 {
            return if h < 0.25 {
                ST_JPRURAL
            } else if h < 0.45 {
                ST_EURO
            } else if h < 0.65 {
                ST_CHINA
            } else if h < 0.80 && t > 0.55 {
                ST_AFRICA
            } else {
                ST_MODERN
            };
        }
        if h < 0.25 {
            ST_EURO
        } else if h < 0.45 {
            ST_CHINA
        } else if h < 0.60 {
            ST_TOKYO
        } else if h < 0.85 {
            ST_MODERN
        } else if t > 0.5 {
            ST_PERSIA
        } else {
            ST_JPRURAL
        }
    }

    pub fn region_style(self, px: f32, py: f32) -> u8 {
        if self.forced_style >= 0 {
            return (self.forced_style as u8).min(ST_CYBER);
        }
        let gx = (px / STYLE_CELL).floor() as i32;
        let gz = (py / STYLE_CELL).floor() as i32;
        let mut best = f32::MAX;
        let mut bc = (gx, gz);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let c = (gx + dx, gz + dz);
                let sp = self.style_seed_pos(c.0, c.1);
                let d0 = px - sp.0;
                let d1 = py - sp.1;
                let e = d0 * d0 + d1 * d1;
                if e < best {
                    best = e;
                    bc = c;
                }
            }
        }
        let sp = self.style_seed_pos(bc.0, bc.1);
        Self::pick_style(self.climate(sp.0, sp.1), r01(bc.0, bc.1, 3103, self.seed))
    }

    pub fn block_style(self, st: u8, u: f32, biome: u8) -> u8 {
        if self.forced_style >= 0 {
            return st;
        }
        if st == ST_TOKYO && u < 0.45 {
            return ST_JPRURAL;
        }
        if st == ST_JPRURAL && u > 0.64 {
            return ST_TOKYO;
        }
        if st == ST_CYBER && u < 0.60 {
            return ST_TOKYO;
        }
        if st == ST_XMAS && biome != B_SNOW {
            return ST_EURO;
        }
        if st == ST_AFRICA && (u > 0.62 || biome == B_SNOW) {
            return ST_MODERN;
        }
        if st == ST_PERSIA && biome == B_SNOW {
            return ST_EURO;
        }
        st
    }

    pub fn raw_road(self, idx: i32, salt: u32) -> bool {
        let s = fdiv(idx, 16);
        let loc = idx - s * 16;
        let pat = PATS[(hsh(s, salt, self.seed) % 12) as usize];
        ((pat >> loc) & 1) != 0
    }

    #[inline]
    pub fn raw_avenue(idx: i32) -> bool {
        idx - fdiv(idx, 16) * 16 < 2
    }

    #[inline]
    fn s_off(fam: usize) -> f32 {
        if fam == 0 { 13.0 } else { 4.0 }
    }

    #[inline]
    fn s_index(cr: f32, fam: usize) -> i32 {
        ((cr - Self::s_off(fam)) / SSP + 0.5).floor() as i32
    }

    #[inline]
    fn stream_on(self, k: i32, fam: usize) -> bool {
        u01(hsh(k, 501 + fam as u32 * 97, self.seed)) < 0.56
    }

    fn meander(self, t: f32, k: i32, fam: usize) -> (f32, f32) {
        let h = hsh(k, 777 + fam as u32 * 13, self.seed);
        let p1 = u01(h) * TAU;
        let p2 = u01(pcg(h)) * TAU;
        let p3 = u01(pcg(h.wrapping_add(1))) * TAU;
        let d = 1.35 * 0.21 * (0.21 * t + p1).cos()
            + 0.62 * 0.47 * (0.47 * t + p2).cos()
            + 0.22 * 1.13 * (1.13 * t + p3).cos();
        let m = 1.35 * (0.21 * t + p1).sin()
            + 0.62 * (0.47 * t + p2).sin()
            + 0.22 * (1.13 * t + p3).sin();
        (m, d)
    }

    fn s_width(self, t: f32, k: i32, fam: usize) -> f32 {
        let h = hsh(k, 909 + fam as u32, self.seed);
        0.50 + 0.10 * (0.31 * t + u01(h) * TAU).sin() + 0.05 * (0.83 * t + u01(pcg(h)) * TAU).sin()
    }

    pub fn stream_query(self, px: f32, py: f32) -> StreamQuery {
        let mut best = StreamQuery {
            sd: 1e9,
            along: 0.0,
            across: 0.0,
            w: 0.0,
            tang_x: 0.0,
            tang_y: 1.0,
            fam: -1,
            k: 0,
        };
        for fam in 0..2 {
            let (cr, al) = if fam == 0 { (px, py) } else { (py, px) };
            let k = Self::s_index(cr, fam);
            if !self.stream_on(k, fam) {
                continue;
            }
            let (m, d) = self.meander(al, k, fam);
            let c = SSP * k as f32 + Self::s_off(fam) + m;
            let inv = 1.0 / (1.0 + d * d).sqrt();
            let acp = (cr - c) * inv;
            let w = self.s_width(al, k, fam);
            let sd = acp.abs() - w;
            if sd < best.sd {
                let (tx, ty) = if fam == 0 {
                    (d * inv, inv)
                } else {
                    (inv, d * inv)
                };
                best = StreamQuery {
                    sd,
                    along: al,
                    across: acp,
                    w,
                    tang_x: tx,
                    tang_y: ty,
                    fam: fam as i32,
                    k,
                };
            }
        }
        best
    }

    pub fn stream_sd(self, px: f32, py: f32) -> f32 {
        self.stream_query(px, py).sd
    }

    fn in_band(self, cr: f32, fam: usize) -> bool {
        let k = Self::s_index(cr, fam);
        if !self.stream_on(k, fam) {
            return false;
        }
        (cr - (SSP * k as f32 + Self::s_off(fam))).abs() < BAND
    }

    fn rail_line_for(band: i32, fam: usize) -> i32 {
        let mut c = if fam == 0 {
            26 * band + 26
        } else {
            26 * band + 17
        };
        let loc = c - fdiv(c, 16) * 16;
        if loc >= 14 {
            c -= 3;
        } else if loc <= 2 {
            c += 3;
        }
        c
    }

    fn rail_on(self, band: i32, fam: usize) -> bool {
        !self.stream_on(band, fam)
            && !self.stream_on(band + 1, fam)
            && u01(hsh(band, 2701 + fam as u32, self.seed)) < 0.72
    }

    pub fn rail_col(self, i: i32) -> bool {
        let band = fdiv(i - 13, 26);
        for d in -1..=1 {
            let b = band + d;
            if self.rail_on(b, 0) && Self::rail_line_for(b, 0) == i {
                return true;
            }
        }
        false
    }

    pub fn rail_row(self, j: i32) -> bool {
        let band = fdiv(j - 4, 26);
        for d in -1..=1 {
            let b = band + d;
            if self.rail_on(b, 1) && Self::rail_line_for(b, 1) == j {
                return true;
            }
        }
        false
    }

    pub fn station_phase(self, line_idx: i32, along: i32) -> i32 {
        let off = (hsh(line_idx, 2703, self.seed) % RS as u32) as i32;
        fmodi(along - off, RS)
    }

    #[inline]
    pub fn super_of(cx: i32, cz: i32) -> (i32, i32) {
        (fdiv(cx, 16), fdiv(cz, 16))
    }

    #[inline]
    pub fn super_interior(cx: i32, cz: i32) -> bool {
        fmodi(cx, 16) >= 2 && fmodi(cz, 16) >= 2
    }

    fn super_has_rail(self, sbx: i32, sbz: i32) -> bool {
        for k in 2..16 {
            if self.rail_col(sbx * 16 + k) || self.rail_row(sbz * 16 + k) {
                return true;
            }
        }
        false
    }

    /// 0 = normal, 1 = lake, 2 = airport
    pub fn super_kind(self, sbx: i32, sbz: i32) -> u8 {
        let h = u01(hsh2(sbx, sbz, 2801, self.seed));
        if h > 0.11 {
            return 0;
        }
        let cx = sbx as f32 * 16.0 + 9.0;
        let cz = sbz as f32 * 16.0 + 9.0;
        let u = self.urb_styled(self.urb_raw(cx, cz));
        if self.super_has_rail(sbx, sbz) {
            return 0;
        }
        if h < 0.045 && u > 0.22 && u < 0.56 && !old_style(self.region_style(cx, cz)) {
            for fam in 0..2 {
                let sbc = if fam == 0 { sbx } else { sbz };
                let lo = sbc * 16 + 2;
                let hi = sbc * 16 + 15;
                let k0 = Self::s_index(lo as f32, fam) - 1;
                let k1 = Self::s_index(hi as f32, fam) + 1;
                for k in k0..=k1 {
                    let sc = SSP * k as f32 + Self::s_off(fam);
                    if self.stream_on(k, fam) && sc > lo as f32 - 3.5 && sc < hi as f32 + 4.5 {
                        return 0;
                    }
                }
            }
            return 2;
        }
        if (0.045..0.11).contains(&h) && u < 0.92 {
            return 1;
        }
        0
    }

    pub fn lake_sd_raw(self, wx: f32, wz: f32) -> f32 {
        let cx = wx.floor() as i32;
        let cz = wz.floor() as i32;
        let (sbx, sbz) = Self::super_of(cx, cz);
        let cen_x = sbx as f32 * 16.0 + 9.0 + (r01(sbx, sbz, 2802, self.seed) - 0.5) * 2.0;
        let cen_z = sbz as f32 * 16.0 + 9.0 + (r01(sbx, sbz, 2803, self.seed) - 0.5) * 2.0;
        let rad_x = 3.6 + r01(sbx, sbz, 2804, self.seed) * 1.8;
        let rad_z = 3.6 + r01(sbx, sbz, 2805, self.seed) * 1.8;
        let dx = (wx - cen_x) / rad_x;
        let dz = (wz - cen_z) / rad_z;
        let a = dz.atan2(dx);
        let wob = 0.12 * (a * 3.0 + (hsh2(sbx, sbz, 2806, self.seed) & 63) as f32).sin()
            + 0.08 * (a * 5.0 + 1.7).sin();
        let sd = ((dx * dx + dz * dz).sqrt() - 1.0 - wob) * rad_x.min(rad_z);
        let lo_x = sbx as f32 * 16.0 + 2.0;
        let hi_x = sbx as f32 * 16.0 + 16.0;
        let lo_z = sbz as f32 * 16.0 + 2.0;
        let hi_z = sbz as f32 * 16.0 + 16.0;
        let edge = (wx - lo_x).min(hi_x - wx).min((wz - lo_z).min(hi_z - wz));
        sd.max(1.6 - edge)
    }

    pub fn lake_sd(self, wx: f32, wz: f32) -> f32 {
        let cx = wx.floor() as i32;
        let cz = wz.floor() as i32;
        if !Self::super_interior(cx, cz) {
            return 1e9;
        }
        let (sbx, sbz) = Self::super_of(cx, cz);
        if self.super_kind(sbx, sbz) != 1 {
            return 1e9;
        }
        self.lake_sd_raw(wx, wz)
    }

    pub fn air_phase(self, sbx: i32, sbz: i32, t: f32) -> f32 {
        (t + self.air_offset(sbx, sbz) * 90.0).rem_euclid(90.0)
    }

    pub fn air_local(self, cx: i32, cz: i32) -> (i32, i32) {
        let (sbx, sbz) = Self::super_of(cx, cz);
        let x = cx - sbx * 16 - 2;
        let z = cz - sbz * 16 - 2;
        if self.air_rot(sbx, sbz) == 1 {
            (z, x)
        } else {
            (x, z)
        }
    }

    pub fn air_rot(self, sbx: i32, sbz: i32) -> u8 {
        (hsh2(sbx, sbz, 2840, self.seed) & 1) as u8
    }

    pub fn air_dir(self, sbx: i32, sbz: i32) -> u8 {
        (hsh2(sbx, sbz, 2851, self.seed) & 1) as u8
    }

    pub fn air_offset(self, sbx: i32, sbz: i32) -> f32 {
        (hsh2(sbx, sbz, 2850, self.seed) >> 24) as f32 / 256.0
    }

    fn air_part(self, cx: i32, cz: i32) -> (u8, (i8, i8), (u8, u8)) {
        let (sbx, sbz) = Self::super_of(cx, cz);
        let rot = self.air_rot(sbx, sbz);
        let (lx, lz) = {
            let x = cx - sbx * 16 - 2;
            let z = cz - sbz * 16 - 2;
            if rot == 1 { (z, x) } else { (x, z) }
        };
        let mut ao = (0i8, 0i8);
        let mut fp = (1u8, 1u8);
        let part = if lz <= 1 && (2..=10).contains(&lx) {
            8
        } else if (2..=3).contains(&lz) && (3..=8).contains(&lx) {
            ao = ((8 - lx) as i8, (3 - lz) as i8);
            fp = (6, 2);
            5
        } else if lz == 3 && lx == 10 {
            6
        } else if (2..=3).contains(&lz) && lx <= 1 {
            ao = ((1 - lx) as i8, (3 - lz) as i8);
            fp = (2, 2);
            7
        } else if (4..=6).contains(&lz) && lx <= 12 {
            3
        } else if (lz == 7 && (1..=12).contains(&lx)) || (lz == 8 && (lx == 2 || lx == 11)) {
            2
        } else if lz == 9 && (1..=12).contains(&lx) {
            1
        } else if lz == 11 && lx == 11 {
            9
        } else {
            4
        };
        if rot == 1 {
            ao = (ao.1, ao.0);
            fp = (fp.1, fp.0);
        }
        (part, ao, fp)
    }

    fn approach_zone(self, cx: i32, cz: i32) -> f32 {
        let (sbx, sbz) = Self::super_of(cx, cz);
        const OFF: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
        for (n, &(ox, oz)) in OFF.iter().enumerate() {
            let abx = sbx + ox;
            let abz = sbz + oz;
            if self.super_kind(abx, abz) != 2 {
                continue;
            }
            let r1 = self.air_rot(abx, abz) == 1;
            if r1 == (oz == 0) {
                continue;
            }
            let cr = ((if r1 { abx } else { abz }) * 16 + 11) as f32 + 0.5;
            let a0 = ((if r1 { abz } else { abx }) * 16 + 3) as f32;
            let a1 = ((if r1 { abz } else { abx }) * 16 + 15) as f32;
            let al = if r1 { cz as f32 + 0.5 } else { cx as f32 + 0.5 };
            let cc = if r1 { cx as f32 + 0.5 } else { cz as f32 + 0.5 };
            let d = if n == 0 || n == 2 { al - a1 } else { a0 - al };
            if d < 0.0 {
                continue;
            }
            if (cc - cr).abs() < 2.5 + d * 0.16 {
                return (1.0 - d / 26.0).clamp(0.0, 1.0);
            }
        }
        0.0
    }

    fn raw_rx(self, i: i32) -> bool {
        self.raw_road(i, SALT_RX) && !self.rail_col(i)
    }

    fn raw_rz(self, j: i32) -> bool {
        self.raw_road(j, SALT_RZ) && !self.rail_row(j)
    }

    fn sep_x(self, i: i32) -> bool {
        self.raw_road(i, SALT_RX) || self.rail_col(i)
    }

    fn sep_z(self, j: i32) -> bool {
        self.raw_road(j, SALT_RZ) || self.rail_row(j)
    }

    fn eff_rx(self, i: i32) -> bool {
        self.raw_rx(i) && !self.in_band(i as f32 + 0.5, 0)
    }

    fn eff_rz(self, j: i32) -> bool {
        self.raw_rz(j) && !self.in_band(j as f32 + 0.5, 1)
    }

    fn prev_rz(self, j: i32) -> i32 {
        for k in 0..10 {
            if self.raw_rz(j - k) {
                return j - k;
            }
        }
        j - 10
    }

    fn prev_rx(self, i: i32) -> i32 {
        for k in 0..10 {
            if self.raw_rx(i - k) {
                return i - k;
            }
        }
        i - 10
    }

    fn keep_p(self, px: f32, py: f32) -> f32 {
        let u = self.urb_styled(self.urb_raw(px, py));
        let t = smoothstep(0.34, 0.54, u);
        0.14 + (1.0 - 0.14) * t
    }

    fn lake_or_field(self, cx: i32, cz: i32) -> bool {
        Self::super_interior(cx, cz) && {
            let (sx, sz) = Self::super_of(cx, cz);
            self.super_kind(sx, sz) != 0
        }
    }

    fn keep_col(self, i: i32, s: i32) -> bool {
        if Self::raw_avenue(i) {
            return true;
        }
        if self.lake_or_field(i, s + 1) {
            return false;
        }
        let k = fdiv(s, 16);
        u01(hsh2(i, k, 333, self.seed)) < self.keep_p(i as f32 + 0.5, (k * 16) as f32 + 9.0)
    }

    fn keep_row(self, j: i32, s: i32) -> bool {
        if Self::raw_avenue(j) {
            return true;
        }
        if self.lake_or_field(s + 1, j) {
            return false;
        }
        let k = fdiv(s, 16);
        u01(hsh2(k, j, 444, self.seed)) < self.keep_p((k * 16) as f32 + 9.0, j as f32 + 0.5)
    }

    fn classify_road(self, i: i32, j: i32) -> (u8, u8) {
        let rx = self.eff_rx(i);
        let rz = self.eff_rz(j);
        if rx && rz {
            let mut zm = self.keep_col(i, self.prev_rz(j - 1));
            let mut zp = self.keep_col(i, j);
            let mut xm = self.keep_row(j, self.prev_rx(i - 1));
            let mut xp = self.keep_row(j, i);
            let mut arms = (xp as u8) | ((xm as u8) << 1) | ((zp as u8) << 2) | ((zm as u8) << 3);
            let ave_z = Self::raw_avenue(j);
            let ave_x = Self::raw_avenue(i);
            if ave_z && !ave_x {
                let loc0 = fmodi(j, 16) == 0;
                let outer_here = if loc0 { zm } else { zp };
                let outer_other = if loc0 {
                    self.keep_col(i, j + 1)
                } else {
                    self.keep_col(i, self.prev_rz(j - 2))
                };
                if !outer_here && !outer_other {
                    arms &= 3;
                    zp = false;
                    zm = false;
                }
            }
            if ave_x && !ave_z {
                let loc0 = fmodi(i, 16) == 0;
                let outer_here = if loc0 { xm } else { xp };
                let outer_other = if loc0 {
                    self.keep_row(j, i + 1)
                } else {
                    self.keep_row(j, self.prev_rx(i - 2))
                };
                if !outer_here && !outer_other {
                    arms &= 12;
                    xp = false;
                    xm = false;
                }
            }
            if arms == 0 {
                return (0, 0);
            }
            if (arms & 12) == 0 {
                return (1, arms);
            }
            if (arms & 3) == 0 {
                return (2, arms);
            }
            let dir = ((xp || xm) as u8) | (((zp || zm) as u8) << 1);
            return (dir, arms);
        }
        if rx {
            if self.keep_col(i, self.prev_rz(j)) {
                return (2, 12);
            }
            return (0, 0);
        }
        if rz {
            if self.keep_row(j, self.prev_rx(i)) {
                return (1, 3);
            }
            return (0, 0);
        }
        (0, 0)
    }

    fn junction_control(self, i: i32, j: i32, ave_a: bool, ave_b: bool) -> u32 {
        let u = self.urb_styled(self.urb_raw(i as f32 + 0.5, j as f32 + 0.5));
        if u > 0.52 && (ave_a || ave_b || u > 0.70) {
            2
        } else {
            1
        }
    }

    fn seg_scan(self, i: i32, j: i32, axis: i32, dir: i32) -> u32 {
        for k in 1..32 {
            let ii = if axis == 0 { i + dir * k } else { i };
            let jj = if axis == 0 { j } else { j + dir * k };
            let (d, _) = self.classify_road(ii, jj);
            let want = if axis == 0 { 1 } else { 2 };
            if d == 3 {
                let cross = if axis == 0 { ii } else { jj };
                let own = if axis == 0 { jj } else { ii };
                let wide = Self::raw_avenue(cross);
                let t = self.junction_control(ii, jj, wide, Self::raw_avenue(own));
                return (k as u32) | (if wide { 32 } else { 0 }) | (t << 6);
            }
            if d != want {
                return (k as u32) | (3 << 6);
            }
        }
        0
    }

    fn ind_at(self, px: f32, py: f32) -> bool {
        let u = self.urb_styled(self.urb_raw(px, py));
        u > 0.50 && u < 0.78 && vnoise(px * 0.05 + 7.3, py * 0.05 + 1.9, 778, self.seed) > 0.67
    }

    fn nb_centre(self, from: i32, dir: i32, axis: usize) -> f32 {
        let mut s = from;
        for _ in 0..3 {
            let is_sep = if axis == 0 {
                self.sep_x(s)
            } else {
                self.sep_z(s)
            };
            if is_sep {
                s += dir;
            } else {
                break;
            }
        }
        let mut e = s;
        for k in 1..9 {
            let n = s + dir * k;
            let is_sep = if axis == 0 {
                self.sep_x(n)
            } else {
                self.sep_z(n)
            };
            if is_sep {
                break;
            }
            e = n;
        }
        (s + e + 1) as f32 * 0.5
    }

    /// Compute the complete procedural layout for a single world cell `(i, j)`.
    pub fn eval_cell(self, i: i32, j: i32) -> CellData {
        let ccx = i as f32 + 0.5;
        let ccz = j as f32 + 0.5;
        let clim = self.climate(ccx, ccz);
        let mut biome = Self::biome_of(clim);
        let mut u = clim[0];

        let mut kind = K_LOT;
        let mut arch = A_NONE;
        let mut road_dir = 0u8;
        let mut arms = 0u8;
        let mut avenue = false;
        let mut rural = false;
        let mut bridge = false;
        let mut sidewalk = true;
        let mut anchor_off = (0i8, 0i8);
        let mut fp = (1u8, 1u8);
        let mut variant = 0u8;
        let mut zone_out = 0u8;
        let mut extra = 0u16;
        let mut seg = 0u32;
        let mut style = self.block_style(self.region_style(ccx, ccz), u, biome);
        let mut w_near_water = true;

        let (rd, r_arms) = self.classify_road(i, j);
        let sq_sd = self.stream_sd(ccx, ccz);
        let rc = self.rail_col(i);
        let rr = self.rail_row(j);

        if rd != 0 {
            kind = K_ROAD;
            arch = A_ROAD;
            road_dir = rd;
            arms = r_arms;
            avenue = match rd {
                3 => Self::raw_avenue(i) || Self::raw_avenue(j),
                2 => Self::raw_avenue(i),
                _ => Self::raw_avenue(j),
            };
            rural = u < 0.40 && !avenue;
            sidewalk = !rural && u > 0.44;
            bridge = sq_sd < 0.64 || rc || rr;
            if rc || rr {
                extra |= 1;
            }
            seg = if rd == 1 {
                self.seg_scan(i, j, 0, -1) | (self.seg_scan(i, j, 0, 1) << 8)
            } else if rd == 2 {
                self.seg_scan(i, j, 1, -1) | (self.seg_scan(i, j, 1, 1) << 8)
            } else {
                self.junction_control(i, j, Self::raw_avenue(i), Self::raw_avenue(j)) << 16
            };
            variant = if rd == 1 {
                fmodi(j, 16) as u8
            } else if rd == 2 {
                fmodi(i, 16) as u8
            } else {
                0
            };
        } else if Self::super_interior(i, j) && {
            let (sx, sz) = Self::super_of(i, j);
            self.super_kind(sx, sz) == 1
        } {
            let (sbx, sbz) = Self::super_of(i, j);
            let ld = self.lake_sd(ccx, ccz);
            biome = Self::biome_of(self.climate(sbx as f32 * 16.0 + 9.0, sbz as f32 * 16.0 + 9.0));
            let h = r01(i, j, 2810, self.seed);
            if ld < 0.25 || sq_sd < 0.70 {
                kind = K_WATER;
                arch = if ld > -0.9 && h < 0.3 {
                    A_REEDS
                } else {
                    A_WATER
                };
                extra |= 2;
            } else {
                kind = K_PARK;
                zone_out = ZN_PARK;
                arch = if h < 0.55 { A_TREES } else { A_PARK };
                extra |= 2;
            }
        } else if Self::super_interior(i, j) && {
            let (sx, sz) = Self::super_of(i, j);
            self.super_kind(sx, sz) == 2
        } {
            let (sbx, sbz) = Self::super_of(i, j);
            let (part, ao, fpo) = self.air_part(i, j);
            biome = Self::biome_of(self.climate(sbx as f32 * 16.0 + 9.0, sbz as f32 * 16.0 + 9.0));
            kind = K_AIR;
            variant = part;
            zone_out = ZN_BUF;
            road_dir = if self.air_rot(sbx, sbz) == 0 { 1 } else { 2 };
            arch = if part <= 3 || part >= 8 {
                A_AIRSTRIP
            } else if part == 5 {
                A_TERMINAL
            } else if part == 6 {
                A_CTOWER
            } else if part == 7 {
                A_HANGAR
            } else {
                A_NONE
            };
            anchor_off = ao;
            fp = fpo;
        } else if rc || rr {
            kind = K_RAIL;
            arch = A_RAIL;
            road_dir = if rc && rr {
                3
            } else if rc {
                2
            } else {
                1
            };
            bridge = sq_sd < 0.64;
            let (line_idx, along) = if rc { (i, j) } else { (j, i) };
            let sph = self.station_phase(line_idx, along);
            if road_dir != 3 && !bridge {
                variant = if sph == 0 {
                    2
                } else if sph == 1 || sph == RS - 1 {
                    1
                } else {
                    0
                };
            }
        } else if sq_sd < 0.70 {
            kind = K_WATER;
            arch = if sq_sd > -0.05 && r01(i, j, 71, self.seed) < 0.65 {
                A_REEDS
            } else {
                A_WATER
            };
        } else {
            let mut bx0 = i;
            let mut bx1 = i;
            let mut bz0 = j;
            let mut bz1 = j;
            for k in 1..9 {
                if self.sep_x(i - k) {
                    break;
                }
                bx0 = i - k;
            }
            for k in 1..9 {
                if self.sep_x(i + k) {
                    break;
                }
                bx1 = i + k;
            }
            for k in 1..9 {
                if self.sep_z(j - k) {
                    break;
                }
                bz0 = j - k;
            }
            for k in 1..9 {
                if self.sep_z(j + k) {
                    break;
                }
                bz1 = j + k;
            }
            let nx = bx1 - bx0 + 1;
            let nz = bz1 - bz0 + 1;
            let bcx = (bx0 + bx1 + 1) as f32 * 0.5;
            let bcz = (bz0 + bz1 + 1) as f32 * 0.5;
            let bclim = self.climate(bcx, bcz);
            let b_u = bclim[0];
            let b_biome = Self::biome_of(bclim);
            let bsq_sd = self.stream_sd(bcx, bcz);
            style = self.block_style(self.region_style(bcx, bcz), b_u, b_biome);
            let wet = bsq_sd < 0.75 * nx.max(nz) as f32 + 0.4;
            let az = self.approach_zone(i, j);
            let near_ave = Self::raw_avenue(bx0 - 1)
                || Self::raw_avenue(bx1 + 1)
                || Self::raw_avenue(bz0 - 1)
                || Self::raw_avenue(bz1 + 1);
            let zr = r01(bx0, bz0, 560, self.seed);
            let xm = self.nb_centre(bx0 - 1, -1, 0);
            let xp = self.nb_centre(bx1 + 1, 1, 0);
            let zm = self.nb_centre(bz0 - 1, -1, 1);
            let zp = self.nb_centre(bz1 + 1, 1, 1);
            let mut touch = false;
            let mut u_min = b_u;
            let mut u_max = b_u;
            for n in 0..8 {
                let ax = if matches!(n, 0 | 4 | 5) {
                    -1
                } else if matches!(n, 1 | 6 | 7) {
                    1
                } else {
                    0
                };
                let azn = if matches!(n, 2 | 4 | 6) {
                    -1
                } else if matches!(n, 3 | 5 | 7) {
                    1
                } else {
                    0
                };
                let nb_x = if ax < 0 {
                    xm
                } else if ax > 0 {
                    xp
                } else {
                    bcx
                };
                let nb_z = if azn < 0 {
                    zm
                } else if azn > 0 {
                    zp
                } else {
                    bcz
                };
                let un = self.urb_styled(self.urb_raw(nb_x, nb_z));
                u_min = u_min.min(un);
                u_max = u_max.max(un);
                if self.ind_at(nb_x, nb_z) {
                    touch = true;
                }
            }
            let mut uz = b_u;
            if b_u > 0.80 && u_min <= 0.64 {
                uz = 0.78;
            }
            if b_u <= 0.64 && u_max > 0.80 {
                uz = 0.66;
            }
            let mut zone = if uz > 0.80 {
                ZN_CBD
            } else if uz > 0.64 {
                if (near_ave && zr < 0.65) || (!near_ave && zr < 0.3) {
                    ZN_COM
                } else {
                    ZN_RESM
                }
            } else if uz > 0.52 {
                if near_ave && zr < 0.4 {
                    ZN_COM
                } else if zr < 0.35 {
                    ZN_RESM
                } else {
                    ZN_RESL
                }
            } else if uz > 0.42 {
                ZN_RESL
            } else if zr < 0.45 {
                ZN_FARM
            } else if zr < 0.92 {
                ZN_WILD
            } else {
                ZN_RESL
            };
            if self.ind_at(bcx, bcz) {
                zone = ZN_IND;
            } else if touch {
                zone = if b_u < 0.46 {
                    ZN_WILD
                } else if zr < 0.40 {
                    ZN_PARK
                } else {
                    ZN_BUF
                };
            }
            if low_scale(style) || style == ST_PERSIA {
                if zone == ZN_CBD {
                    zone = ZN_COM;
                }
                if style == ST_AFRICA && (zone == ZN_COM || zone == ZN_RESM) {
                    zone = ZN_RESL;
                }
                if style == ST_JPRURAL && zone == ZN_RESM {
                    zone = ZN_RESL;
                }
                if zone == ZN_IND {
                    zone = if style == ST_XMAS {
                        ZN_PARK
                    } else if style == ST_AFRICA || style == ST_JPRURAL {
                        ZN_FARM
                    } else {
                        ZN_BUF
                    };
                }
                if style == ST_AFRICA && zone == ZN_BUF {
                    zone = ZN_WILD;
                }
            }
            let rail_adj = self.rail_col(bx0 - 1)
                || self.rail_col(bx1 + 1)
                || self.rail_row(bz0 - 1)
                || self.rail_row(bz1 + 1);
            let zc = r01(bx0, bz0, 563, self.seed);
            let mut civic = 0u8;
            if !wet && nx >= 2 && nz >= 2 && az <= 0.0 {
                if (zone == ZN_RESL || zone == ZN_RESM) && zc < 0.07 && style != ST_AFRICA {
                    civic = 1;
                } else if matches!(zone, ZN_RESL | ZN_WILD | ZN_FARM)
                    && b_u > 0.30
                    && b_u < 0.56
                    && zc > 0.93
                {
                    civic = 2;
                } else if zone == ZN_BUF
                    && zc < 0.12
                    && (3..=5).contains(&nx)
                    && (3..=5).contains(&nz)
                    && !old_style(style)
                    && !rail_adj
                {
                    civic = 3;
                } else if zone == ZN_COM && zc > 0.92 {
                    civic = 4;
                }
            }
            let p_w = if rail_adj || az > 0.0 {
                0.0
            } else if b_u > 0.5 {
                0.11
            } else {
                0.07
            };
            let p_park = if b_u > 0.78 {
                0.09
            } else if b_u > 0.52 {
                0.13
            } else {
                0.0
            };
            let rb = r01(bx0, bz0, 555, self.seed);
            zone_out = zone;
            let raw_road_here = self.sep_x(i) || self.sep_z(j);

            if civic == 3 && !raw_road_here {
                kind = K_PLAZA;
                arch = A_STADIUM;
                fp = (nx as u8, nz as u8);
                anchor_off = ((bx1 - i) as i8, (bz1 - j) as i8);
                biome = b_biome;
                u = b_u;
            } else if civic != 0 && civic != 3 && !raw_road_here {
                biome = b_biome;
                u = b_u;
                let centre = i == bx0 + nx / 2 && j == bz0 + nz / 2;
                let h = r01(i, j, 557, self.seed);
                if civic == 1 {
                    kind = K_LOT;
                    arch = if centre {
                        A_SCHOOL
                    } else if h < 0.55 {
                        A_SPORTS
                    } else if h < 0.75 {
                        A_PLAYGROUND
                    } else {
                        A_TREES
                    };
                    variant = 3;
                } else if civic == 2 {
                    kind = K_PARK;
                    arch = if centre {
                        A_CHAPEL
                    } else if h < 0.82 {
                        A_CEMETERY
                    } else {
                        A_TREES
                    };
                    variant = 4;
                } else {
                    kind = K_LOT;
                    arch = if h < 0.85 { A_MARKET } else { A_TREES };
                }
            } else if !wet
                && !raw_road_here
                && zone != ZN_IND
                && zone != ZN_FARM
                && (3..=5).contains(&nx)
                && (3..=5).contains(&nz)
                && rb < p_w
            {
                kind = K_PLAZA;
                arch = A_WONDER;
                fp = (nx as u8, nz as u8);
                anchor_off = ((bx1 - i) as i8, (bz1 - j) as i8);
                biome = b_biome;
                u = b_u;
                w_near_water = bsq_sd < 3.5;
            } else if !raw_road_here && (zone == ZN_PARK || (zone <= ZN_RESL && rb > 1.0 - p_park))
            {
                kind = K_PARK;
                arch = A_PARK;
                biome = b_biome;
                u = b_u;
                variant = u8::from(i - bx0 == nx / 2 && j - bz0 == nz / 2);
            } else {
                let mut merged = false;
                if zone == ZN_CBD && !raw_road_here && sq_sd > 2.2 && !rail_adj && az <= 0.0 {
                    let gx0 = bx0 + 2 * fdiv(i - bx0, 2);
                    let gz0 = bz0 + 2 * fdiv(j - bz0, 2);
                    if gx0 < bx1 && gz0 < bz1 {
                        let gcl = self.climate(gx0 as f32 + 1.0, gz0 as f32 + 1.0);
                        let pm = smoothstep(0.66, 0.95, gcl[0]) * 0.75;
                        let gsq = self.stream_sd(gx0 as f32 + 1.0, gz0 as f32 + 1.0);
                        if r01(gx0, gz0, 556, self.seed) < pm && gsq > 2.0 {
                            merged = true;
                            arch = A_SKY;
                            fp = (2, 2);
                            anchor_off = ((gx0 + 1 - i) as i8, (gz0 + 1 - j) as i8);
                            u = gcl[0];
                            biome = Self::biome_of(gcl);
                        }
                    }
                }
                if !merged {
                    let h = r01(i, j, 557, self.seed);
                    let h2 = r01(i, j, 558, self.seed);
                    let riverside = sq_sd < 2.4;
                    let edge = i == bx0 || i == bx1 || j == bz0 || j == bz1;
                    let centre = i == bx0 + nx / 2 && j == bz0 + nz / 2;
                    u = b_u;
                    biome = b_biome;
                    arch = match zone {
                        ZN_CBD => {
                            if h < 0.60 {
                                A_TOWER
                            } else if h < 0.80 {
                                A_MIDRISE
                            } else if h < 0.88 {
                                A_ROUND
                            } else if h < 0.94 {
                                A_SHOP
                            } else {
                                A_TREES
                            }
                        }
                        ZN_COM => {
                            if edge {
                                if h < 0.55 {
                                    A_SHOP
                                } else if h < 0.90 {
                                    A_MIDRISE
                                } else {
                                    A_TREES
                                }
                            } else if h < 0.68 {
                                A_MIDRISE
                            } else {
                                A_TREES
                            }
                        }
                        ZN_RESM => {
                            if h < 0.42 {
                                A_MIDRISE
                            } else if h < 0.80 {
                                A_TOWNHOUSE
                            } else if h < 0.88 && edge {
                                A_SHOP
                            } else {
                                A_TREES
                            }
                        }
                        ZN_RESL => {
                            if centre && r01(bx0, bz0, 561, self.seed) < 0.3 {
                                A_CHURCH
                            } else if h < 0.68 {
                                A_HOUSE
                            } else if h < 0.80 {
                                if b_u > 0.48 { A_TOWNHOUSE } else { A_HOUSE }
                            } else if h < 0.96 {
                                A_TREES
                            } else if edge {
                                A_SHOP
                            } else {
                                A_HOUSE
                            }
                        }
                        ZN_IND => {
                            if h < 0.30 {
                                A_FACTORY
                            } else if h < 0.65 {
                                A_WAREHOUSE
                            } else if h < 0.77 {
                                A_TANKS
                            } else if h < 0.82 {
                                A_TREES
                            } else {
                                A_NONE
                            }
                        }
                        ZN_BUF => {
                            if zr < 0.72 {
                                if h < 0.40 {
                                    A_WAREHOUSE
                                } else if h < 0.55 {
                                    A_MIDRISE
                                } else if h < 0.90 {
                                    A_TREES
                                } else {
                                    A_NONE
                                }
                            } else if h < 0.45 {
                                A_MIDRISE
                            } else if h < 0.65 {
                                if edge { A_SHOP } else { A_MIDRISE }
                            } else {
                                A_TREES
                            }
                        }
                        ZN_FARM => {
                            if centre {
                                A_FARM
                            } else if h < 0.10 {
                                A_HOUSE
                            } else if h < 0.76 {
                                A_FIELD
                            } else if h < 0.90 {
                                A_TREES
                            } else {
                                A_NONE
                            }
                        }
                        _ => {
                            if biome == B_SAND {
                                if h < 0.32 { A_TREES } else { A_NONE }
                            } else if h < 0.58 {
                                A_TREES
                            } else {
                                A_NONE
                            }
                        }
                    };
                    if raw_road_here {
                        arch = if zone == ZN_FARM && h < 0.5 {
                            A_FIELD
                        } else if h < if b_u > 0.52 { 0.75 } else { 0.6 } {
                            A_TREES
                        } else {
                            A_NONE
                        };
                    }
                    if arch == A_NONE && (zone == ZN_IND || zone == ZN_BUF) && !raw_road_here {
                        variant = 2;
                    }
                    let hc = r01(i, j, 564, self.seed);
                    let on_ave = Self::raw_avenue(i - 1)
                        || Self::raw_avenue(i + 1)
                        || Self::raw_avenue(j - 1)
                        || Self::raw_avenue(j + 1);
                    let modern = !old_style(style);
                    if edge
                        && on_ave
                        && modern
                        && hc < 0.05
                        && matches!(zone, ZN_RESL | ZN_BUF | ZN_COM)
                    {
                        arch = A_GAS;
                    } else if edge
                        && on_ave
                        && hc > 0.955
                        && matches!(zone, ZN_COM | ZN_RESM | ZN_BUF)
                    {
                        arch = A_FIRE;
                    } else if edge
                        && modern
                        && hc > 0.92
                        && hc <= 0.955
                        && matches!(zone, ZN_COM | ZN_CBD)
                    {
                        arch = A_POLICE;
                    } else if centre
                        && modern
                        && near_ave
                        && hc < 0.25
                        && r01(bx0, bz0, 567, self.seed) < 0.22
                        && matches!(zone, ZN_RESM | ZN_COM)
                    {
                        arch = A_HOSPITAL;
                    } else if centre
                        && hc > 0.75
                        && matches!(zone, ZN_CBD | ZN_COM)
                        && r01(bx0, bz0, 565, self.seed) < 0.25
                    {
                        arch = A_TOWNHALL;
                    } else if matches!(zone, ZN_RESL | ZN_RESM) && hc > 0.90 && arch == A_TREES {
                        arch = A_PLAYGROUND;
                    }
                    let wn = vnoise(ccx * 0.06 + 3.1, ccz * 0.06 + 8.7, 566, self.seed);
                    if zone == ZN_WILD
                        && biome != B_SAND
                        && wn > 0.70
                        && fmodi(i, 3) == 0
                        && fmodi(j, 3) == 1
                        && b_u < 0.40
                        && u_max < 0.50
                        && !riverside
                        && !matches!(style, ST_CHINA | ST_AFRICA | ST_XMAS)
                        && az <= 0.0
                    {
                        arch = A_WIND;
                    }
                    if matches!(zone, ZN_WILD | ZN_FARM | ZN_BUF)
                        && biome == B_SAND
                        && wn > 0.62
                        && hc < 0.6
                        && modern
                    {
                        arch = A_SOLAR;
                    }
                    if biome == B_SAND
                        && matches!(arch, A_HOUSE | A_TOWNHOUSE)
                        && style == ST_MODERN
                    {
                        arch = A_ADOBE;
                    }
                    if biome == B_SNOW && arch == A_HOUSE && h2 < 0.45 {
                        arch = A_CABIN;
                    }
                    if biome == B_MUD && b_u < 0.52 && arch == A_HOUSE && h2 < 0.45 {
                        arch = A_STILT;
                    }
                    if biome == B_SAND && arch == A_FIELD && h2 < 0.5 {
                        arch = A_TREES;
                    }
                    if riverside && matches!(arch, A_FACTORY | A_TANKS) {
                        arch = if h2 < 0.6 { A_WAREHOUSE } else { A_TREES };
                    }
                    if riverside && matches!(arch, A_TOWER | A_ROUND) {
                        arch = if h2 < 0.6 { A_TREES } else { A_MIDRISE };
                    }
                    if riverside && arch == A_FIELD {
                        arch = A_TREES;
                    }
                    if arch == A_CHURCH {
                        arch = match style {
                            ST_TOKYO | ST_JPRURAL => A_SHRINE,
                            ST_CHINA => A_TEMPLE,
                            ST_PERSIA => A_MOSQUE,
                            ST_XMAS => {
                                if h2 < 0.6 {
                                    A_XTREE
                                } else {
                                    A_CHURCH
                                }
                            }
                            ST_CYBER => A_HOLO,
                            _ => A_CHURCH,
                        };
                    }
                    if style == ST_AFRICA
                        && matches!(
                            arch,
                            A_HOUSE
                                | A_TOWNHOUSE
                                | A_CABIN
                                | A_ADOBE
                                | A_STILT
                                | A_MIDRISE
                                | A_SHOP
                        )
                    {
                        arch = A_HUTS;
                    }
                    if low_scale(style) && matches!(arch, A_MIDRISE | A_TOWER | A_ROUND | A_SKY) {
                        arch = if style == ST_JPRURAL {
                            A_HOUSE
                        } else {
                            A_TOWNHOUSE
                        };
                    }
                    if style == ST_JPRURAL && arch == A_FIELD && h2 < 0.75 {
                        arch = A_PADDY;
                    }
                    if style != ST_MODERN
                        && style != ST_AFRICA
                        && matches!(arch, A_CABIN | A_ADOBE | A_STILT)
                    {
                        arch = A_HOUSE;
                    }
                    if az > 0.0 {
                        let tall = matches!(
                            arch,
                            A_TOWER
                                | A_ROUND
                                | A_MIDRISE
                                | A_HOSPITAL
                                | A_TOWNHALL
                                | A_WIND
                                | A_CHURCH
                                | A_SHRINE
                                | A_TEMPLE
                                | A_MOSQUE
                                | A_XTREE
                                | A_HOLO
                                | A_FACTORY
                                | A_TANKS
                                | A_FIRE
                                | A_POLICE
                        );
                        let home = matches!(
                            arch,
                            A_HOUSE
                                | A_TOWNHOUSE
                                | A_CABIN
                                | A_ADOBE
                                | A_STILT
                                | A_HUTS
                                | A_PLAYGROUND
                        );
                        if tall {
                            arch = if matches!(zone, ZN_IND | ZN_BUF | ZN_COM | ZN_CBD) {
                                if h2 < 0.7 { A_WAREHOUSE } else { A_NONE }
                            } else {
                                A_TREES
                            };
                        }
                        if home {
                            if matches!(zone, ZN_FARM | ZN_WILD) {
                                arch = A_FIELD;
                            } else if h2 < 0.55 {
                                arch = A_TREES;
                            } else {
                                arch = A_PARK;
                                kind = K_PARK;
                                variant = 0;
                            }
                        }
                        if arch == A_NONE && !raw_road_here {
                            variant = 2;
                        }
                    }
                }
            }
            if !raw_road_here && fp == (1, 1) {
                let st0 = self.rail_col(i - 1) && self.station_phase(i - 1, j) == 0;
                let st1 = self.rail_col(i + 1) && self.station_phase(i + 1, j) == 0;
                let st2 = self.rail_row(j - 1) && self.station_phase(j - 1, i) == 0;
                let st3 = self.rail_row(j + 1) && self.station_phase(j + 1, i) == 0;
                if st0 || st1 || st2 || st3 {
                    kind = K_LOT;
                    arch = A_STATION;
                    anchor_off = (0, 0);
                    variant = if st0 {
                        1
                    } else if st1 {
                        2
                    } else if st2 {
                        3
                    } else {
                        4
                    };
                }
            }
        }

        let ax = i + anchor_off.0 as i32;
        let az = j + anchor_off.1 as i32;
        let mut seed = hsh2(ax, az, 999, self.seed);
        if arch == A_WONDER && !w_near_water {
            for _ in 0..4 {
                if wonder_body(seed, biome) == WB_LIGHTHOUSE {
                    seed = pcg(seed ^ 0x5bd1_e995);
                }
            }
        }
        let cat = obj_cat(arch);
        let top = obj_top(arch, seed, fp, u, biome, style).clamp(0, 250) as u8;
        let sh_h = obj_shadow(arch, seed, fp, u, biome).clamp(0, 255) as u8;
        let ins = obj_inset(arch, seed);
        let ac_x = ax as f32 + 1.0 - fp.0 as f32 * 0.5;
        let ac_z = az as f32 + 1.0 - fp.1 as f32 * 0.5;
        let progress_key = -(ac_x + ac_z) + (u01(hsh2(ax, az, 1234, self.seed)) - 0.5) * 2.6;

        CellData {
            wx: i,
            wz: j,
            kind,
            biome,
            style,
            arch,
            cat,
            road_dir,
            arms,
            avenue,
            rural,
            bridge,
            sidewalk,
            variant,
            zone: zone_out,
            extra,
            seg,
            anchor_off,
            fp,
            seed,
            urbanity: u,
            top,
            sh_h,
            ins,
            progress_key,
        }
    }
}

#[inline]
pub fn low_scale(st: u8) -> bool {
    matches!(st, ST_JPRURAL | ST_CHINA | ST_XMAS | ST_AFRICA)
}

#[inline]
pub fn old_style(st: u8) -> bool {
    matches!(st, ST_CHINA | ST_AFRICA | ST_JPRURAL)
}

pub fn obj_cat(arch: u8) -> u8 {
    match arch {
        A_WONDER | A_STADIUM | A_TOWNHALL | A_TEMPLE | A_MOSQUE | A_XTREE | A_HOLO => CAT_WONDER,
        A_TREES | A_PARK | A_FIELD | A_REEDS | A_CEMETERY | A_SPORTS | A_PLAYGROUND | A_PADDY
        | A_POOL => CAT_FLORA,
        A_NONE | A_ROAD | A_RAIL | A_AIRSTRIP | A_WATER => CAT_NONE,
        _ => CAT_BUILD,
    }
}

/// Decoded procedural layout for one cell in the toroidal cache.
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub struct CellData {
    pub wx: i32,
    pub wz: i32,
    pub kind: u8,
    pub biome: u8,
    pub style: u8,
    pub arch: u8,
    pub cat: u8,
    pub road_dir: u8,
    pub arms: u8,
    pub avenue: bool,
    pub rural: bool,
    pub bridge: bool,
    pub sidewalk: bool,
    pub variant: u8,
    pub zone: u8,
    pub extra: u16,
    pub seg: u32,
    pub anchor_off: (i8, i8),
    pub fp: (u8, u8),
    pub seed: u32,
    pub urbanity: f32,
    pub top: u8,
    pub sh_h: u8,
    pub ins: u8,
    pub progress_key: f32,
}

impl CellData {
    #[inline]
    pub fn is_anchor(&self) -> bool {
        self.anchor_off == (0, 0)
    }
}

/// Parametric box building spec (`decodeBld`).
#[derive(Clone, Copy, Debug)]
pub struct BldSpec {
    pub l: i32,
    pub r: i32,
    pub off: i32,
    pub nt: u8,
    pub h0: i32,
    pub h1: i32,
    pub h2: i32,
    pub i1: i32,
    pub i2: i32,
    pub wall: usize,
    pub trim: usize,
    pub glass: usize,
    pub roofc: usize,
    pub win: u8,
    pub fl: i32,
    pub crown: u8,
    pub crown_h: i32,
    pub gf: i32,
    pub top: i32,
    pub h: i32,
}

pub fn pick_wall(s: u32, biome: u8, arch: u8) -> usize {
    if biome == B_SAND {
        const T: [usize; 4] = [R_SANDST, R_CREAM, R_ADOBE, R_WHITE];
        return T[si(s, 41, 4)];
    }
    if arch == A_TOWER || arch == A_SKY {
        const T: [usize; 6] = [R_CONC, R_WHITE, R_CREAM, R_SLATE, R_BRICK2, R_STONE];
        return T[si(s, 41, 6)];
    }
    const T: [usize; 10] = [
        R_BRICK, R_CREAM, R_WHITE, R_PINK, R_YELLOW, R_MINT, R_SKY, R_BRICK2, R_CONC, R_PEACH,
    ];
    T[si(s, 41, 10)]
}

pub fn pick_glass(s: u32) -> usize {
    const T: [usize; 4] = [R_GLASS, R_GLASS2, R_GLASSD, R_GLASS];
    T[si(s, 43, 4)]
}

pub fn pick_roof(s: u32, biome: u8) -> usize {
    if biome == B_SAND {
        const T: [usize; 3] = [R_TERRA, R_SANDST, R_COPPER];
        return T[si(s, 47, 3)];
    }
    const T: [usize; 6] = [R_TERRA, R_SLATE, R_COPPER, R_ROOFR, R_ROOFB, R_TERRA];
    T[si(s, 47, 6)]
}

pub fn decode_bld(arch: u8, s: u32, u: f32, biome: u8) -> BldSpec {
    let mut b = BldSpec {
        l: 6,
        r: 6,
        off: 1,
        nt: 1,
        h0: 10,
        h1: 0,
        h2: 0,
        i1: 0,
        i2: 0,
        wall: pick_wall(s, biome, arch),
        trim: R_WHITE,
        glass: pick_glass(s),
        roofc: pick_roof(s, biome),
        win: W_GRID,
        fl: 4,
        crown: C_FLAT,
        crown_h: 4,
        gf: 0,
        top: 24,
        h: 10,
    };
    let dense = smoothstep(0.55, 0.95, u);
    if arch == A_SHOP {
        b.l = 6;
        b.r = 6;
        b.off = 1;
        b.fl = 4;
        b.h0 = 8 + 2 * si(s, 1, 2) as i32;
        b.win = W_GRID;
        b.gf = 2;
        b.crown = if sr(s, 2) < 0.16 { C_BILL } else { C_FLAT };
    } else if arch == A_MIDRISE {
        let big = sr(s, 3) < 0.7;
        b.l = if big { 8 } else { 6 };
        b.r = b.l;
        b.off = if big { 0 } else { 1 };
        b.fl = 4 + si(s, 4, 2) as i32;
        let floors = 4 + si(s, 5, 4) as i32 + (dense * 4.0) as i32;
        b.h0 = floors * b.fl;
        const WS: [u8; 5] = [W_GRID, W_BALC, W_ARCH, W_RIBBON, W_GRID];
        b.win = WS[si(s, 6, 5)];
        if b.wall == R_BRICK || b.wall == R_BRICK2 {
            b.win = if sr(s, 7) < 0.6 { W_ARCH } else { W_GRID };
        }
        b.gf = si(s, 8, 3) as i32;
        const CR: [u8; 8] = [
            C_FLAT, C_TANK, C_GARDEN, C_FLAT, C_BILL, C_FLAT, C_TANK, C_GARDEN,
        ];
        b.crown = CR[si(s, 9, 8)];
        if big && sr(s, 10) < 0.3 {
            b.nt = 2;
            b.i1 = 2;
            b.h1 = (1 + si(s, 11, 2) as i32) * b.fl;
        }
    } else {
        let sky = arch == A_SKY;
        b.l = if sky { 14 + 2 * si(s, 12, 2) as i32 } else { 8 };
        b.r = b.l;
        b.off = if sky { (16 - b.l) / 2 } else { 0 };
        b.fl = if sky { 4 } else { 3 + si(s, 13, 2) as i32 };
        const WS: [u8; 5] = [W_CURTAIN, W_VERT, W_SMALL, W_GRID, W_CURTAIN];
        b.win = WS[si(s, 14, 5)];
        let hr = sr(s, 15);
        let total = if sky {
            (78.0 + hr * 52.0 + dense * 18.0) as i32
        } else {
            (42.0 + hr * 40.0 + dense * 28.0) as i32
        };
        b.nt = if sky {
            2 + si(s, 16, 2) as u8
        } else {
            1 + si(s, 16, 2) as u8
        };
        let podium = (3 + si(s, 20, 2) as i32) * b.fl;
        if b.nt == 1 {
            b.h0 = total;
        } else if b.nt == 2 {
            b.h0 = podium;
            b.h1 = (total - b.h0).max(b.fl);
            b.i1 = if sky { 2 } else { 1 };
        } else {
            b.h0 = podium;
            b.h2 = ((total - podium) as f32 * 0.2) as i32;
            b.h1 = (total - b.h0 - b.h2).max(b.fl);
            b.i1 = 2;
            b.i2 = 4;
        }
        b.h0 -= b.h0 % b.fl;
        b.h1 -= b.h1 % b.fl;
        b.h2 -= b.h2 % b.fl;
        const CR: [u8; 8] = [
            C_ANTENNA, C_SPIRE, C_PYRAMID, C_DOME, C_STEP, C_HELI, C_FLAT, C_ANTENNA,
        ];
        b.crown = CR[si(s, 17, 8)];
        b.gf = 1;
        if b.wall == R_BRICK2 || b.wall == R_STONE {
            b.win = W_GRID;
            if b.crown == C_HELI {
                b.crown = C_STEP;
            }
        }
    }
    b.h = b.h0 + b.h1 + b.h2;
    let h_tot = b.h;
    let lt = b.l - 2 * if b.nt == 3 { b.i2 } else { b.i1 };
    b.crown_h = match b.crown {
        C_ANTENNA => 14 + si(s, 18, 12) as i32,
        C_SPIRE => 3 * lt + 10,
        C_PYRAMID => 2 * lt + 2,
        C_DOME => lt + 8,
        C_STEP => 26,
        C_BILL => 14,
        C_TANK => 12,
        _ => 4,
    };
    b.top = h_tot + b.l + b.r + 2 * b.off + b.crown_h + 2;
    b
}

#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub struct HouseSpec {
    pub l: i32,
    pub r: i32,
    pub h: i32,
    pub roof: u8,
    pub rh: i32,
    pub wall: usize,
    pub roofc: usize,
    pub fs0: i32,
    pub ft0: i32,
    pub chim: bool,
    pub top: i32,
}

pub fn decode_house(s: u32, biome: u8, arch: u8) -> HouseSpec {
    let mut l = 4 + 2 * si(s, 21, 2) as i32;
    let mut r = 4 + 2 * si(s, 22, 2) as i32;
    if arch == A_CABIN {
        l = 6;
        r = 4;
    }
    let mut h = 6 + si(s, 23, 4) as i32;
    let mut roof = si(s, 24, 3) as u8;
    if biome == B_SAND || arch == A_ADOBE {
        roof = RF_FLAT;
    }
    let steep = biome == B_SNOW || sr(s, 25) < 0.4 || arch == A_CABIN;
    if roof == RF_HIP {
        l = r;
    }
    let rlen = if roof == RF_GABLE_T { l } else { r };
    let rh = match roof {
        RF_FLAT => 0,
        RF_HIP => {
            if steep {
                2 * l
            } else {
                l
            }
        }
        _ => {
            if steep {
                (3 * rlen) / 2
            } else {
                rlen / 2
            }
        }
    };
    let mut wall = pick_wall(s, biome, A_HOUSE);
    let mut roofc = pick_roof(s, biome);
    if arch == A_CABIN {
        wall = R_WOOD;
        roofc = if sr(s, 26) < 0.5 { R_ROOFR } else { R_SLATE };
    }
    if arch == A_ADOBE {
        wall = if sr(s, 26) < 0.5 { R_ADOBE } else { R_SANDST };
        h = 7 + si(s, 27, 6) as i32;
    }
    let fs0 =
        ((8 - l) / 2 + (si(s, 28, 3) as i32 - 1) * i32::from((8 - l) / 2 > 0)).clamp(0, 8 - l);
    let ft0 =
        ((8 - r) / 2 + (si(s, 29, 3) as i32 - 1) * i32::from((8 - r) / 2 > 0)).clamp(0, 8 - r);
    let chim = roof != RF_FLAT && sr(s, 30) < 0.7;
    let mut top = h + l + r + fs0 + ft0 + rh + 12;
    if arch == A_ADOBE {
        top += 8;
    }
    HouseSpec {
        l,
        r,
        h,
        roof,
        rh,
        wall,
        roofc,
        fs0,
        ft0,
        chim,
        top,
    }
}

pub fn tree_kind(s: u32, biome: u8, style: u8, slot: u32) -> u8 {
    let r = sr(s, 60 + slot);
    match style {
        ST_TOKYO | ST_JPRURAL => {
            if biome == B_SNOW {
                return if r < 0.6 { T_CONE } else { T_PINEJ };
            }
            return if r < 0.32 {
                T_SAKURA
            } else if r < 0.58 {
                T_PINEJ
            } else if r < 0.78 {
                T_BAMBOO
            } else if r < 0.9 {
                T_CONE
            } else {
                T_GINKGO
            };
        }
        ST_CHINA => {
            return if r < 0.32 {
                T_WILLOW
            } else if r < 0.55 {
                T_PINEJ
            } else if r < 0.75 {
                T_GINKGO
            } else if r < 0.9 {
                T_BAMBOO
            } else {
                T_SAKURA
            };
        }
        ST_EURO => {
            return if biome == B_SNOW {
                if r < 0.7 { T_CONE } else { T_BIRCH }
            } else if r < 0.5 {
                T_ROUND
            } else if r < 0.78 {
                T_CYPRESS
            } else {
                T_BIRCH
            };
        }
        ST_PERSIA => {
            return if r < 0.45 {
                T_CYPRESS
            } else if r < 0.75 {
                T_PALM
            } else {
                T_BUSH
            };
        }
        ST_XMAS => {
            return if r < 0.45 {
                T_XFIR
            } else if r < 0.9 {
                T_CONE
            } else {
                T_BIRCH
            };
        }
        ST_AFRICA => {
            return if r < 0.5 {
                T_ACACIA
            } else if r < 0.72 {
                T_BAOBAB
            } else if r < 0.86 {
                T_BUSH
            } else {
                T_PALM
            };
        }
        ST_CYBER => {
            return if r < 0.2 {
                T_NEON
            } else if r < 0.68 {
                T_ROUND
            } else if r < 0.84 {
                T_CONE
            } else {
                T_BUSH
            };
        }
        _ => {}
    }
    match biome {
        B_SNOW => {
            if r < 0.82 {
                T_CONE
            } else {
                T_BIRCH
            }
        }
        B_SAND => {
            if r < 0.55 {
                T_PALM
            } else if r < 0.85 {
                T_CACTUS
            } else {
                T_BUSH
            }
        }
        B_MUD => {
            if r < 0.4 {
                T_WILLOW
            } else if r < 0.8 {
                T_ROUND
            } else {
                T_BUSH
            }
        }
        B_CITY => {
            if r < 0.7 {
                T_ROUND
            } else if r < 0.85 {
                T_BIRCH
            } else {
                T_CONE
            }
        }
        _ => {
            if r < 0.55 {
                T_ROUND
            } else if r < 0.75 {
                T_CONE
            } else if r < 0.88 {
                T_BIRCH
            } else {
                T_BUSH
            }
        }
    }
}

pub fn tree_height(kind: u8, s: u32, slot: u32) -> i32 {
    let r = sr(s, 70 + slot);
    match kind {
        T_CYPRESS => 16 + (r * 8.0) as i32,
        T_ACACIA | T_BAOBAB | T_BAMBOO | T_NEON | T_BIRCH => 14 + (r * 6.0) as i32,
        T_PINEJ => 11 + (r * 5.0) as i32,
        T_XFIR | T_PALM => 15 + (r * 7.0) as i32,
        T_CONE => 14 + (r * 9.0) as i32,
        T_BUSH => 5 + (r * 3.0) as i32,
        T_CACTUS => 9 + (r * 6.0) as i32,
        T_WILLOW => 14 + (r * 5.0) as i32,
        _ => 13 + (r * 7.0) as i32,
    }
}

pub fn wonder_top(s: u32, biome: u8, fp: (u8, u8)) -> i32 {
    let n = fp.0.min(fp.1) as i32 * 8;
    let b = wonder_body(s, biome);
    let base = 4 * (fp.0 as i32 + fp.1 as i32) + 10;
    match b {
        WB_LATTICE | WB_NEEDLE => (base + 186).min(250),
        WB_OBELISK | WB_CLOCK | WB_LIGHTHOUSE => (base + 168).min(250),
        WB_ARCH => (base + 128).min(250),
        WB_COLOSSEUM => 40 + fp.0 as i32 * 8 + fp.1 as i32 * 8,
        _ => (40 + 3 * n + fp.0 as i32 * 8 + fp.1 as i32 * 8).min(168),
    }
}

pub fn obj_shadow(arch: u8, seed: u32, fp: (u8, u8), u: f32, biome: u8) -> i32 {
    match arch {
        A_SHOP | A_MIDRISE | A_TOWER | A_SKY => {
            let b = decode_bld(arch, seed, u, biome);
            (b.h + b.crown_h / 3).min(255)
        }
        A_HOUSE | A_CABIN | A_ADOBE => {
            let h = decode_house(seed, biome, arch);
            h.h + h.rh / 2
        }
        A_TOWNHOUSE | A_STADIUM | A_TERMINAL | A_HANGAR => 16,
        A_HUTS | A_PARK => 8,
        A_ROUND => 52,
        A_FACTORY | A_TANKS | A_TREES | A_SCHOOL | A_POLICE | A_FIRE => 14,
        A_WAREHOUSE | A_STILT => 12,
        A_CHURCH | A_CHAPEL | A_HOSPITAL | A_XTREE => 30,
        A_FARM => 10,
        A_TOWNHALL | A_CTOWER => 34,
        A_TEMPLE | A_SHRINE => 24,
        A_MOSQUE | A_WIND => 40,
        A_HOLO => 50,
        A_STATION => 18,
        A_WONDER => ((wonder_top(seed, biome, fp) * 11) / 20).min(255),
        _ => 0,
    }
}

pub fn obj_inset(arch: u8, _seed: u32) -> u8 {
    match arch {
        A_WONDER | A_STADIUM | A_PARK => 3,
        A_TOWER | A_SKY | A_MIDRISE | A_FACTORY | A_WAREHOUSE => 1,
        _ => 2,
    }
}

pub fn wonder_body(s: u32, biome: u8) -> u8 {
    match biome {
        B_SAND => {
            const T: [u8; 5] = [WB_PYRAMID, WB_ZIGGURAT, WB_OBELISK, WB_DOMEHALL, WB_PYRAMID];
            T[si(s, 91, 5)]
        }
        B_SNOW => {
            const T: [u8; 5] = [WB_ONION, WB_PAGODA, WB_CLOCK, WB_LIGHTHOUSE, WB_NEEDLE];
            T[si(s, 91, 5)]
        }
        B_MUD => {
            const T: [u8; 4] = [WB_ZIGGURAT, WB_PAGODA, WB_WHEEL, WB_TEMPLE];
            T[si(s, 91, 4)]
        }
        _ => si(s, 92, WB_COUNT) as u8,
    }
}

pub fn obj_top(arch: u8, seed: u32, fp: (u8, u8), u: f32, biome: u8, style: u8) -> i32 {
    match arch {
        A_NONE => -1,
        A_SHOP | A_MIDRISE | A_TOWER | A_SKY => {
            decode_bld(arch, seed, u, biome).top + i32::from(style == ST_CYBER) * 8
        }
        A_HOUSE | A_CABIN | A_ADOBE => {
            if style != ST_MODERN {
                52
            } else {
                decode_house(seed, biome, arch).top
            }
        }
        A_TOWNHOUSE => {
            if style == ST_TOKYO || style == ST_CYBER {
                56
            } else {
                48
            }
        }
        A_HUTS => 30,
        A_ROUND => 8 + 92 + 16,
        A_FACTORY | A_CHURCH => 72,
        A_WAREHOUSE => 34,
        A_TANKS | A_FARM | A_FIRE => 44,
        A_STILT => 36,
        A_TREES | A_PARK => 46,
        A_FIELD | A_PADDY => 24,
        A_WONDER => wonder_top(seed, biome, fp),
        A_ROAD => 50,
        A_REEDS => 22,
        A_SCHOOL | A_POLICE => 40,
        A_HOSPITAL => 64,
        A_GAS | A_MARKET | A_AIRSTRIP | A_RAIL => 30,
        A_TOWNHALL => 76,
        A_CEMETERY | A_SPORTS | A_PLAYGROUND => 26,
        A_CHAPEL => 52,
        A_STADIUM => 24 + 8 * (fp.0 as i32 + fp.1 as i32) + 20,
        A_WIND | A_MOSQUE => 96,
        A_SOLAR => 20,
        A_SHRINE => 60,
        A_TEMPLE => 84,
        A_XTREE => 90,
        A_HOLO => 110,
        A_STATION => 56,
        A_TERMINAL => 8 * (fp.0 as i32 + fp.1 as i32) + 26,
        A_CTOWER => 80,
        A_HANGAR => 8 * (fp.0 as i32 + fp.1 as i32) + 20,
        _ => 48,
    }
}

/// Toroidal `256×256` cell layout cache: only newly scrolled strips are computed.
pub struct LayoutCache {
    cells: Vec<CellData>,
    valid: bool,
    bx: i32,
    bz: i32,
    cfg: WorldConfig,
}

impl LayoutCache {
    pub const SIZE: i32 = 256;

    pub fn new() -> Self {
        Self {
            cells: vec![CellData::default(); (Self::SIZE * Self::SIZE) as usize],
            valid: false,
            bx: 0,
            bz: 0,
            cfg: WorldConfig::default(),
        }
    }

    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    pub fn update(&mut self, bx: i32, bz: i32, cfg: WorldConfig) {
        let full = !self.valid
            || self.cfg.seed != cfg.seed
            || self.cfg.forced_style != cfg.forced_style
            || (bx - self.bx).abs() >= Self::SIZE
            || (bz - self.bz).abs() >= Self::SIZE;

        if full {
            for dz in 0..Self::SIZE {
                let wz = bz + dz;
                let tz = fmodi(wz, Self::SIZE) as usize;
                for dx in 0..Self::SIZE {
                    let wx = bx + dx;
                    let tx = fmodi(wx, Self::SIZE) as usize;
                    self.cells[tz * Self::SIZE as usize + tx] = cfg.eval_cell(wx, wz);
                }
            }
        } else {
            let dx = bx - self.bx;
            let dz = bz - self.bz;
            if dx == 0 && dz == 0 {
                return;
            }
            if dx > 0 {
                self.fill_rect(
                    self.bx + Self::SIZE,
                    bx + Self::SIZE - 1,
                    bz,
                    bz + Self::SIZE - 1,
                    cfg,
                );
            } else if dx < 0 {
                self.fill_rect(bx, self.bx - 1, bz, bz + Self::SIZE - 1, cfg);
            }
            let kx0 = bx.max(self.bx);
            let kx1 = bx.min(self.bx) + Self::SIZE - 1;
            if dz > 0 {
                self.fill_rect(kx0, kx1, self.bz + Self::SIZE, bz + Self::SIZE - 1, cfg);
            } else if dz < 0 {
                self.fill_rect(kx0, kx1, bz, self.bz - 1, cfg);
            }
        }
        self.valid = true;
        self.bx = bx;
        self.bz = bz;
        self.cfg = cfg;
    }

    fn fill_rect(&mut self, x0: i32, x1: i32, z0: i32, z1: i32, cfg: WorldConfig) {
        if x1 < x0 || z1 < z0 {
            return;
        }
        for wz in z0..=z1 {
            let tz = fmodi(wz, Self::SIZE) as usize;
            let row = tz * Self::SIZE as usize;
            for wx in x0..=x1 {
                let tx = fmodi(wx, Self::SIZE) as usize;
                self.cells[row + tx] = cfg.eval_cell(wx, wz);
            }
        }
    }

    #[inline]
    pub fn get(&self, wx: i32, wz: i32) -> &CellData {
        let tx = fmodi(wx, Self::SIZE) as usize;
        let tz = fmodi(wz, Self::SIZE) as usize;
        &self.cells[tz * Self::SIZE as usize + tx]
    }

    /// Overwrite one cell (tests build controlled scenes; `update` must not run
    /// afterwards or it re-evaluates the cell).
    #[cfg(test)]
    pub fn set_cell(&mut self, wx: i32, wz: i32, cell: CellData) {
        let tx = fmodi(wx, Self::SIZE) as usize;
        let tz = fmodi(wz, Self::SIZE) as usize;
        self.cells[tz * Self::SIZE as usize + tx] = cell;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_layout_matches_full_eval() {
        let cfg = WorldConfig {
            seed: 42,
            forced_style: -1,
        };
        let mut cache = LayoutCache::new();
        cache.update(-64, -64, cfg);
        cache.update(-60, -61, cfg);
        for wz in -20..20 {
            for wx in -20..20 {
                let cached = cache.get(wx, wz);
                let direct = cfg.eval_cell(wx, wz);
                assert_eq!(cached.wx, wx);
                assert_eq!(cached.wz, wz);
                assert_eq!(cached.arch, direct.arch);
                assert_eq!(cached.style, direct.style);
                assert_eq!(cached.biome, direct.biome);
            }
        }
    }
}
