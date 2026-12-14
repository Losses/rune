//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/neon-street/{state.wgsl,update.wgsl,glyphs.wgsl}`.

use std::f32::consts::TAU;

use crate::scene::rv::{
    UpdateContext, V2, V3, V4, fract, mix, mix3, rv_float24, rv_linear_to_oklab, rv_luma,
    rv_oklab_to_linear, rv_unit, v2, v3, v4,
};

const HALF: f32 = 3.6;
const UNIT: f32 = 4.5;
const STOREY: f32 = 3.2;
const BLOCK: f32 = 9.0;
const ROAD: f32 = 2.9;
const ROWS: usize = 28;
const LIGHT_ROWS: usize = 48;
const LIGHT_STRINGS: usize = 28;
const DEG: f32 = 0.017_453_3;
const SCROLL_EASE: f32 = 0.25;

// Shop kinds
const KONBINI: f32 = 0.0;
const IZAKAYA: f32 = 1.0;
const GAMES: f32 = 2.0;
const BOUTIQUE: f32 = 3.0;
const DRUGSTORE: f32 = 4.0;
const CAFE: f32 = 5.0;
const BAR: f32 = 6.0;
const VENDING: f32 = 7.0;
const SHUTTER: f32 = 8.0;

// Burst hero kinds
const HERO_TORII: f32 = 0.0;
const HERO_BIKE: f32 = 1.0;
const HERO_SIGNAL: f32 = 2.0;
const HERO_LAMP: f32 = 3.0;
const HERO_VENDING: f32 = 4.0;
const HERO_SHRINE: f32 = 5.0;
const HERO_KINDS: f32 = 6.0;

const WORD_COUNT: usize = 91;
const WORD_CODES: [u32; WORD_COUNT] = [
    50462976, 100990980, 4278781959, 4294904586, 4294905100, 4294967054, 4294905871, 4294906120,
    4294906378, 4294906899, 4279632149, 4279834647, 4280032026, 4294909469, 4294909721, 4294910240,
    4280558370, 4294911525, 4294912039, 4294912553, 4294913067, 808398381, 4294914609, 4294967091,
    4281742644, 4281940023, 1027357498, 4294967102, 4294918207, 4294918721, 4294919235, 4294919749,
    4282992711, 4294921034, 4294921241, 4294921805, 4294922035, 4283433728, 1392595537, 4294923604,
    4283629910, 1515804759, 4284153946, 4294918492, 4294925917, 4284571743, 4284769122, 4284966501,
    4294909032, 4294928650, 4278727530, 4294906987, 4278873452, 4285558638, 4285662321, 4285887603,
    4294906998, 58217335, 4294914845, 4294908793, 4294933370, 4294967048, 4294967051, 4294967163,
    4294967164, 4294967165, 4294967166, 4294967056, 4294967167, 4294967168, 4294967169, 4294967058,
    4294967072, 4294967170, 4294967071, 4294967171, 4294967172, 4294967173, 4294967174, 4294967175,
    4294967176, 4294967177, 4294967178, 4294967179, 4294967180, 4294938253, 4294938767, 4294939281,
    4294920243, 4294939400, 4294940052,
];

// Inputs order from neon-street/scene.toml (18 inputs).
const IN_BEAT: usize = 0;
const IN_TICK: usize = 1;
const IN_CUE_MID: usize = 2;
const IN_SIGNAL: usize = 3;
const IN_REWRITES: usize = 4;
const IN_LABEL: usize = 5;
const IN_SECTION: usize = 6;
const IN_TEMPO: usize = 7;
const IN_METER: usize = 8;
const IN_DRIVE: usize = 9;
const IN_NEXT_ENERGY: usize = 10;
const IN_PACE: usize = 11;
const IN_BLOOM: usize = 12;
const IN_ENERGY: usize = 13;
const IN_AUDIBLE: usize = 14;
const IN_CUE_IN: usize = 15;
const IN_BRIGHT: usize = 16;
const IN_BASS_SWELL: usize = 17;

// Params order from neon-street/scene.toml (53 params -> 55 floats).
const P_CRUISE: usize = 0;
const P_CRUISE_HIGH: usize = 1;
const P_ENERGY_SPEED: usize = 2;
const P_PUSH: usize = 3;
const P_EASE: usize = 4;
const P_ACCEL: usize = 5;
const P_BUILD_BARS: usize = 6;
const P_BUILD: usize = 7;
const P_SAME_VIEW: usize = 8;
const P_YAW: usize = 9;
const P_YAW_VAR: usize = 10;
const P_EYE: usize = 11;
const P_HIGH_EYE: usize = 12;
const P_OVERVIEW_HEIGHT: usize = 13;
const P_OVERVIEW_PITCH: usize = 14;
const P_SWING: usize = 15;
const P_SWITCH_SHARE: usize = 16;
const P_DARK_QUIET: usize = 17;
const P_ENERGY_LIGHT: usize = 18;
const P_BASS_GLOW: usize = 19;
const P_STREET_SIGNS: usize = 20;
const P_STREET_TORII: usize = 21;
const P_STREET_THINGS: usize = 22;
const P_SHRINES: usize = 23;
const P_ARCHES: usize = 24;
const P_ROOF_TORII: usize = 25;
const P_PEOPLE: usize = 26;
const P_DETAIL: usize = 27;
const P_SIGN_SATURATION: usize = 28;
const P_EXPOSURE: usize = 29;
const P_AMBIENT: usize = 30;
const P_GLOW: usize = 31;
const P_CHROMA: usize = 32;
const P_BLUR: usize = 33;
const P_WET: usize = 34;
const P_PUDDLES: usize = 35;
const P_SHEEN: usize = 36;
const P_SPILL: usize = 37;
const P_WET_DARK: usize = 38;
const P_ROUGHNESS: usize = 39;
const P_FOG: usize = 40;
const P_COOL_SHADOWS: usize = 41;
const P_PALETTE: usize = 42;
const P_PALETTE_KEY: usize = 43;
const P_RELIEF: usize = 44;
const P_INK: usize = 45;
const P_INK_WIDTH: usize = 46;
const P_HALFTONE: usize = 47;
const P_CRUSH: usize = 48;
const P_POSTERIZE: usize = 49;
const P_ACCENT: usize = 50;
const P_PLAYER_COLOUR: usize = 51;
const P_THEME: usize = 52; // 52, 53, 54

#[allow(dead_code)]
const _UNUSED_CONSTS_OK: usize = P_SWITCH_SHARE
    + P_ENERGY_LIGHT
    + P_BASS_GLOW
    + P_ROOF_TORII
    + P_DETAIL
    + P_SIGN_SATURATION
    + P_AMBIENT
    + P_GLOW
    + P_BLUR
    + P_WET
    + P_PUDDLES
    + P_SHEEN
    + P_SPILL
    + P_WET_DARK
    + P_ROUGHNESS
    + P_FOG
    + P_COOL_SHADOWS
    + P_PALETTE
    + P_PALETTE_KEY
    + P_RELIEF
    + P_INK
    + P_INK_WIDTH
    + P_HALFTONE
    + P_CRUSH
    + P_POSTERIZE
    + P_ACCENT
    + P_REWRITES_MARKER
    + P_SECTION_MARKER;
const P_REWRITES_MARKER: usize = IN_REWRITES + IN_SECTION + IN_BRIGHT + IN_BASS_SWELL;
const P_SECTION_MARKER: usize = 0;

pub struct NeonStreetState {
    pos: V3,
    yaw: f32,
    pitch: f32,
    roll: f32,
    lens: f32,
    lat: f32,
    eye: f32,
    yaw_base: f32,
    pitch_base: f32,
    view: f32,
    vel: f32,
    vtarget: f32,
    ring_time: f32,
    ring_gap: f32,
    sway: f32,
    sway_v: f32,
    sway_n: f32,
    sway_time: f32,
    scroll: f32,
    scroll_v: f32,
    scroll_t: f32,
    scroll_time: f32,
    theme_ramp: [V4; 4],
    cuts: u32,
    clear: f32,
    dark: f32,
    changes: f32,
    district: f32,
    signal: f32,
    colour: f32,
    hero: V4,
    row0: f32,
    m0_base: f32,
    row_sign: [V4; ROWS * 2],
    row_shop: [V4; ROWS * 2],
    row_front: [V4; ROWS * 2],
    row_people: [V4; ROWS * 6],
    light_shop: [V4; LIGHT_ROWS * 2],
    light_sign_col: [V4; LIGHT_ROWS * 2],
    light_sign_geom: [V4; LIGHT_ROWS * 2],
    light_string: [V4; LIGHT_STRINGS],
}

impl Default for NeonStreetState {
    fn default() -> Self {
        Self {
            pos: V3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            lens: 1.0,
            lat: 0.0,
            eye: 3.0,
            yaw_base: 0.0,
            pitch_base: 0.0,
            view: 0.0,
            vel: 4.2,
            vtarget: 4.2,
            ring_time: 0.0,
            ring_gap: 0.5,
            sway: 0.0,
            sway_v: 0.0,
            sway_n: 0.0,
            sway_time: 0.0,
            scroll: 0.0,
            scroll_v: 0.0,
            scroll_t: 0.0,
            scroll_time: 0.0,
            theme_ramp: [V4::default(); 4],
            cuts: 0,
            clear: 0.0,
            dark: 0.0,
            changes: 0.0,
            district: 0.0,
            signal: 1.0,
            colour: 0.0,
            hero: V4::default(),
            row0: 0.0,
            m0_base: 0.0,
            row_sign: [V4::default(); ROWS * 2],
            row_shop: [V4::default(); ROWS * 2],
            row_front: [V4::default(); ROWS * 2],
            row_people: [V4::default(); ROWS * 6],
            light_shop: [V4::default(); LIGHT_ROWS * 2],
            light_sign_col: [V4::default(); LIGHT_ROWS * 2],
            light_sign_geom: [V4::default(); LIGHT_ROWS * 2],
            light_string: [V4::default(); LIGHT_STRINGS],
        }
    }
}

#[inline]
fn h21(p: V2) -> f32 {
    let mut p3 = V3(p.0 * 0.1031, p.1 * 0.1031, p.0 * 0.1031);
    p3 = V3(fract(p3.0), fract(p3.1), fract(p3.2));
    let d = p3.dot(V3(p3.1 + 33.33, p3.2 + 33.33, p3.0 + 33.33));
    p3 = V3(p3.0 + d, p3.1 + d, p3.2 + d);
    fract((p3.0 + p3.1) * p3.2)
}

#[inline]
fn p_at(params: &[f32], idx: usize) -> f32 {
    params.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn i_at(inputs: &[f32], idx: usize) -> f32 {
    inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn crossing(n: f32) -> bool {
    n - BLOCK * (n / BLOCK).floor() < 0.5
}

#[inline]
fn busy(n: f32) -> f32 {
    h21(v2((n / BLOCK).floor(), 77.7))
}

#[inline]
fn lantern_block(n: f32) -> bool {
    h21(v2((n / BLOCK).floor(), 12.1)) < 0.35
}

#[inline]
fn merged(k: f32, s: f32) -> bool {
    h21(v2(k, s * 5.3 + 2.0)) < 0.4 && !crossing(2.0 * k) && !crossing(2.0 * k + 1.0)
}

#[inline]
fn first_row(n: f32, s: f32) -> f32 {
    let k = (n * 0.5).floor();
    if merged(k, s) { 2.0 * k } else { n }
}

#[inline]
fn rows_of(n: f32, s: f32) -> f32 {
    if merged((n * 0.5).floor(), s) {
        2.0
    } else {
        1.0
    }
}

#[inline]
fn inset_of(n: f32, s: f32) -> f32 {
    let h = h21(v2(first_row(n, s), s * 2.1 + 21.1));
    if h < 0.4 {
        0.5 + 1.6 * fract(h * 7.3)
    } else {
        0.0
    }
}

#[inline]
fn wall_x(n: f32, s: f32) -> f32 {
    HALF + inset_of(n, s)
}

#[inline]
fn front_kind(n: f32, s: f32) -> f32 {
    h21(v2(first_row(n, s) + 12.7, s + 12.7))
}

#[inline]
fn height_of(i: i32, n: f32) -> f32 {
    if i == 0 || crossing(n) {
        return 0.0;
    }
    let s = if i > 0 { 1.0 } else { -1.0 };
    if i.abs() == 1 {
        let h = h21(v2(first_row(n, s), s * 3.7 + 11.0));
        let floors = if h > 0.88 {
            10.0 + (fract(h * 13.0) * 6.0).floor()
        } else {
            2.0 + (h * 7.5).floor()
        };
        return STOREY * floors + 3.0;
    }
    let h = h21(v2((n * 0.5).floor() * 1.3 + i as f32 * 17.1, 4.7));
    if h < 0.06 {
        return 0.0;
    }
    STOREY * (3.0 + (h * h * 16.0).floor()) + 3.0
}

#[inline]
fn shop_kind(n: f32, s: f32) -> f32 {
    (h21(v2(n + 8.3, s + 8.3)) * 9.0).floor()
}

#[inline]
fn palette(i: f32) -> V3 {
    if i < 1.0 {
        v3(1.0, 0.07, 0.05)
    } else if i < 2.0 {
        v3(1.0, 0.68, 0.08)
    } else if i < 3.0 {
        v3(1.0, 0.84, 0.6)
    } else if i < 4.0 {
        v3(0.84, 0.93, 1.0)
    } else if i < 5.0 {
        v3(1.0, 0.33, 0.06)
    } else if i < 6.0 {
        v3(0.1, 0.78, 0.3)
    } else if i < 7.0 {
        v3(0.12, 0.33, 1.0)
    } else {
        v3(1.0, 0.15, 0.42)
    }
}

#[inline]
fn neon(k: f32, district: f32, sign_sat: f32) -> V3 {
    let r = fract(k);
    let ring = if r < 0.3 {
        0.0
    } else if r < 0.46 {
        1.0
    } else if r < 0.62 {
        2.0
    } else if r < 0.72 {
        3.0
    } else if r < 0.82 {
        4.0
    } else if r < 0.9 {
        5.0
    } else if r < 0.97 {
        6.0
    } else {
        7.0
    };
    let i = if fract(r * 7.31) < 0.3 {
        if district < 0.25 {
            0.0
        } else if district < 0.5 {
            1.0
        } else if district < 0.75 {
            2.0
        } else {
            4.0
        }
    } else {
        ring
    };
    let c = palette(i);
    mix3(V3::splat(rv_luma(c)), c, sign_sat)
}

#[inline]
fn shop_colour(n: f32, s: f32, district: f32, sign_sat: f32) -> V3 {
    if crossing(n) {
        return V3::ZERO;
    }
    let id = v2(n, s);
    let kind = shop_kind(n, s);
    let nc = neon(h21(v2(id.0 + 5.5, id.1 + 5.5)), district, sign_sat);
    if kind == KONBINI {
        v3(0.85, 0.95, 1.0) * 1.1
    } else if kind == IZAKAYA {
        v3(1.0, 0.5, 0.2) * 0.8
    } else if kind == GAMES {
        mix3(nc, v3(1.0, 1.0, 1.0), 0.5) * 1.2
    } else if kind == BOUTIQUE {
        v3(1.0, 0.85, 0.7) * 0.3
    } else if kind == DRUGSTORE {
        v3(1.0, 0.95, 0.7) * 1.2
    } else if kind == CAFE {
        v3(1.0, 0.65, 0.35) * 0.55
    } else if kind == BAR {
        nc * 0.25
    } else if kind == VENDING {
        let pick = if h21(v2(id.0 + 2.2, id.1 + 2.2)) >= 0.5 {
            1.0
        } else {
            0.0
        };
        mix3(v3(0.9, 0.95, 1.0), v3(1.0, 0.25, 0.2), pick) * 0.5
    } else {
        V3::ZERO
    }
}

#[inline]
fn sign_lit(id: V2, dark: f32, section: f32) -> f32 {
    let h = h21(v2(id.0 * 3.71 + section * 1.37, id.1 * 3.71 + 2.9));
    if h >= dark { 1.0 } else { 0.0 }
}

#[inline]
fn sign_colour(n: f32, s: f32, district: f32, dark: f32, section: f32, sign_sat: f32) -> V3 {
    let id = v2(n, s);
    let strength = if h21(v2(id.0 + 6.1, id.1 + 6.1)) > 0.4 {
        2.2
    } else {
        1.2
    };
    neon(h21(v2(id.0 + 4.7, id.1 + 4.7)), district, sign_sat)
        * strength
        * sign_lit(id, dark, section)
}

#[inline]
fn string_z(m: f32) -> f32 {
    m * 2.0 * UNIT + 2.1
}

#[inline]
fn string_on(m: f32) -> bool {
    let n = (string_z(m) / UNIT).floor();
    !crossing(n) && lantern_block(n) && h21(v2(m, 31.7)) < 0.85
}

#[inline]
fn string_y_base(m: f32) -> f32 {
    5.2 + 0.9 * h21(v2(m, 2.3))
}

#[inline]
fn lantern_colour(m: f32) -> V3 {
    if h21(v2(m, 5.9)) < 0.35 {
        v3(1.0, 0.82, 0.58) * 2.2
    } else {
        v3(1.0, 0.3, 0.15) * 2.4
    }
}

#[inline]
fn vendings_of(n: f32, s: f32) -> f32 {
    2.0 + (h21(v2(n + 97.1, s + 97.1)) * 2.0).floor()
}

#[inline]
fn stream(k: f32, song: f32) -> V2 {
    let v = match k as u32 {
        0 => 1.25,
        1 => -1.15,
        _ => 0.95,
    };
    v2(v * song, v)
}

#[inline]
fn aim(eye: V3, at: V3) -> V2 {
    let d = at - eye;
    v2((-d.0).atan2(d.2), d.1.atan2(v2(d.0, d.2).length()))
}

impl NeonStreetState {
    #[inline]
    fn random(&self, ctx: &UpdateContext, n: u32) -> f32 {
        let s = (ctx.shot.seed * 16_777_215.0).max(0.0) as u32;
        rv_unit(s.wrapping_mul(2_654_435_761).wrapping_add(n))
    }

    #[inline]
    fn song_random(&self, ctx: &UpdateContext, n: u32) -> f32 {
        rv_unit(
            ctx.frame
                .song_seed
                .wrapping_mul(2_654_435_761)
                .wrapping_add(n),
        )
    }

    #[inline]
    fn hero_row(&self, n: f32) -> bool {
        self.hero.3 > 0.5 && n == self.hero.1
    }

    #[inline]
    fn arch_on(&self, n: f32, params: &[f32]) -> bool {
        let b = (n / BLOCK).floor();
        n - b * BLOCK > 0.5 && n - b * BLOCK < 1.5 && h21(v2(b, 61.1)) < p_at(params, P_ARCHES)
    }

    #[inline]
    fn pole_on(&self, n: f32) -> bool {
        !self.hero_row(n) && !lantern_block(n) && !crossing(n) && fract(n * 0.5) < 0.25
    }

    #[inline]
    fn street_torii(&self, n: f32, params: &[f32]) -> bool {
        if self.hero_row(n) {
            return self.hero.0 == HERO_TORII;
        }
        h21(v2(n, 64.3)) < p_at(params, P_STREET_TORII)
            && !crossing(n)
            && !self.arch_on(n, params)
            && !self.pole_on(n)
    }

    fn sign_of(&self, n: f32, s: f32, params: &[f32]) -> V4 {
        if self.street_torii(n, params) || self.hero_row(n) {
            return V4::default();
        }
        let id = v2(n, s);
        let block = (n / BLOCK).floor();
        let hb = height_of(s as i32, n);
        let hero =
            n - block * BLOCK == 1.0 + (h21(v2(block + 5.5, s + 5.5)) * (BLOCK - 1.0)).floor();
        let ss = p_at(params, P_STREET_SIGNS);
        if hero && hb > 9.0 && h21(v2(id.0 + 8.8, id.1 + 8.8)) < (2.5 * ss).min(1.0) {
            return v4(
                n * UNIT + 0.5 + 2.5 * h21(v2(id.0 + 3.9, id.1 + 3.9)),
                1.35,
                3.2,
                hb - 0.5,
            );
        }
        let b = busy(n);
        let y0 = 3.4 + 1.4 * h21(v2(id.0 + 1.3, id.1 + 1.3));
        let y1 =
            (y0 + 3.0 + 7.0 * h21(v2(id.0 + 2.6, id.1 + 2.6)) * mix(0.6, 1.0, b)).min(hb - 0.4);
        let mut on = if h21(v2(id.0 + 0.9, id.1 + 0.9)) < mix(0.4, 0.95, b) * ss {
            1.0
        } else {
            0.0
        };
        if y1 - y0 < 1.6 || crossing(n) {
            on = 0.0;
        }
        v4(
            n * UNIT + 0.4 + 3.4 * h21(v2(id.0 + 3.9, id.1 + 3.9)),
            (0.6 + 0.45 * h21(v2(id.0 + 5.2, id.1 + 5.2))) * mix(0.9, 1.15, b) * on,
            y0,
            y1,
        )
    }

    fn furniture(&self, n: f32, s: f32, params: &[f32]) -> f32 {
        if crossing(n) {
            return 0.0;
        }
        if self.hero_row(n) && s == self.hero.2 && self.hero.0 != HERO_TORII {
            let kind = self.hero.0;
            if kind == HERO_BIKE {
                return 6.0;
            }
            if kind == HERO_VENDING {
                return 5.0;
            }
            if kind == HERO_SHRINE {
                return 4.0;
            }
            return 0.0;
        }
        let id = v2(n, s);
        if h21(v2(id.0 + 91.3, id.1 + 91.3)) < p_at(params, P_SHRINES) {
            return 4.0;
        }
        let kind = shop_kind(n, s);
        if kind == SHUTTER || kind == VENDING {
            return 0.0;
        }
        let r = h21(v2(id.0 + 92.7, id.1 + 92.7)) / p_at(params, P_STREET_THINGS).max(1e-3);
        if r < 0.28 {
            1.0
        } else if r < 0.62 {
            2.0
        } else if r < 0.8 {
            3.0
        } else if r < 1.0 {
            5.0
        } else {
            0.0
        }
    }

    fn awning_on(&self, n: f32, s: f32, params: &[f32]) -> bool {
        let kind = shop_kind(n, s);
        let some = h21(v2(n + 41.1, s + 41.1)) < 0.5;
        !crossing(n)
            && !(self.hero_row(n) && s == self.hero.2)
            && self.furniture(n, s, params) != 4.0
            && (kind == CAFE || (some && (kind == BOUTIQUE || kind == DRUGSTORE)))
    }

    fn person(&self, m: f32, k: f32, ctx: &UpdateContext) -> V4 {
        let id = v2(m, k * 3.3);
        if h21(v2(id.0 + 1.1, id.1 + 1.1)) > p_at(ctx.params, P_PEOPLE) * 0.75 {
            return V4::default();
        }
        let way = stream(k, ctx.frame.song);
        let z = (m + h21(v2(id.0 + 3.3, id.1 + 3.3))) * UNIT + way.0;
        let x = (h21(v2(id.0 + 4.4, id.1 + 4.4)) * 2.0 - 1.0) * (ROAD - 0.3);
        let height = 1.55 + 0.3 * h21(v2(id.0 + 5.5, id.1 + 5.5));
        v4(x, z, height, way.0.abs() * 2.6 + h21(id) * TAU)
    }

    #[inline]
    fn person_in_row(&self, n: f32, k: f32, j: f32, song: f32) -> f32 {
        ((n * UNIT - stream(k, song).0) / UNIT).floor() + j
    }

    fn frame_hero(&mut self, kind: f32, n: f32, s: f32, back: f32) {
        self.hero = v4(kind, n, s, 1.0);
        let z = n * UNIT;
        let wall = wall_x(n, s);
        let (mut eye, at) = if kind == HERO_TORII {
            (
                v3(s * 1.6, 1.4, z + 2.25 - 1.8),
                v3(-s * 0.6, 4.2, z + 2.25),
            )
        } else if kind == HERO_BIKE {
            let front = s * (wall - 1.6);
            (
                v3(front - s * 1.0, 0.75, z + 2.25 - 0.9),
                v3(front + s * 0.1, 0.72, z + 2.25),
            )
        } else if kind == HERO_SIGNAL {
            let head = v3(s * (HALF - 2.75), 5.15, z + 1.2);
            (v3(-s * 0.9, 1.5, head.2 - 2.0), head - v3(0.0, 0.4, 0.0))
        } else if kind == HERO_LAMP {
            let pole = v3(s * (HALF - 0.4), 0.0, z + 2.25);
            (
                v3(pole.0 - s * 1.3, 1.3, pole.2 - 2.5),
                v3(pole.0, 3.9, pole.2),
            )
        } else if kind == HERO_VENDING {
            let mid = z + 0.5 + 0.475 * vendings_of(n, s);
            (
                v3(s * (wall - 2.5), 1.35, mid - 1.9),
                v3(s * (wall - 0.75), 1.2, mid + 0.1),
            )
        } else {
            let mid = z + 2.25;
            (
                v3(s * (wall - 2.5), 0.7, mid - 1.7),
                v3(s * (wall - 1.0), 1.15, mid),
            )
        };
        let ex = at.0 + (eye.0 - at.0) * back;
        let ez = at.2 + (eye.2 - at.2) * back;
        eye = v3(ex, eye.1, ez);
        let look = aim(eye, at);
        self.lat = eye.0;
        self.eye = eye.1;
        self.pos.2 = eye.2;
        self.yaw_base = look.0;
        self.pitch_base = look.1;
    }

    fn cut(&mut self, ctx: &UpdateContext) {
        let label = if i_at(ctx.inputs, IN_CUE_MID) > 0.5 {
            i_at(ctx.inputs, IN_LABEL)
        } else {
            -1.0
        };
        let same_view = (p_at(ctx.params, P_SAME_VIEW) + 0.5).max(0.0) as u32 == 1;
        let styled = label >= 0.0 && same_view;
        let k = label + 1.0;
        let r1 = self.random(ctx, 1);
        let r2 = self.random(ctx, 2);
        let r3 = self.random(ctx, 3);
        let sg = if r3 < 0.5 { -1.0 } else { 1.0 };
        let view = ctx.shot.index.min(7) as f32;
        let was = self.view;
        let before = self.hero;
        self.view = view;
        self.pos.2 = self.random(ctx, 4) * 2000.0;
        self.hero = V4::default();

        if view == 7.0 {
            self.eye = 20.0;
            self.lat = (r3 - 0.5) * 2.0;
            self.yaw_base = (r1 - 0.5) * 10.0 * DEG;
            self.pitch_base = -0.62;
        } else if view == 5.0 || view == 6.0 {
            let mut n = (self.pos.2 / UNIT).floor() + 3.0;
            for _ in 0..3 {
                if crossing(n) || self.arch_on(n, ctx.params) {
                    n += 1.0;
                }
            }
            let mut kind = (self.random(ctx, 8) * HERO_KINDS)
                .floor()
                .min(HERO_KINDS - 1.0);
            if view == 6.0 && was == 5.0 && before.3 > 0.5 {
                let other = (self.random(ctx, 8) * (HERO_KINDS - 1.0))
                    .floor()
                    .min(HERO_KINDS - 2.0);
                kind = (before.0 + 1.0 + other) % HERO_KINDS;
            }
            self.frame_hero(kind, n, sg, if view == 5.0 { 1.35 } else { 1.0 });
        } else if view == 4.0 {
            self.eye = 2.2;
            self.lat = sg * (0.6 + 0.8 * r2);
            self.yaw_base = -sg * (1.0 + 3.0 * r1) * DEG;
            self.pitch_base = 0.04;
        } else if view == 3.0 {
            self.eye = p_at(ctx.params, P_OVERVIEW_HEIGHT) * (0.85 + 0.3 * r1);
            self.lat = (r3 - 0.5) * 6.0;
            self.yaw_base = (r1 - 0.5) * 30.0 * DEG;
            self.pitch_base = -p_at(ctx.params, P_OVERVIEW_PITCH) * DEG;
        } else if view == 2.0 {
            self.eye = p_at(ctx.params, P_HIGH_EYE);
            self.lat = (r3 - 0.5) * 1.6;
            self.yaw_base = (r1 - 0.5) * 8.0 * DEG;
            self.pitch_base = -0.26;
        } else if view == 1.0 {
            let half = (0.72 * ctx.frame.aspect).atan();
            let turn = ((p_at(ctx.params, P_YAW) + r2 * p_at(ctx.params, P_YAW_VAR)) * DEG)
                .min(half - 12.0 * DEG)
                .clamp(8.0 * DEG, 45.0 * DEG);
            self.eye = 2.2;
            self.lat = -sg * (0.6 + 0.8 * r1);
            self.yaw_base = -sg * turn;
            self.pitch_base = 0.06;
        } else {
            self.eye = p_at(ctx.params, P_EYE);
            self.lat = (r3 - 0.5) * 1.2;
            self.yaw_base = (r1 - 0.5) * 6.0 * DEG;
            self.pitch_base = 0.03 + 0.05 * r3;
        }
        if label >= 0.0 || self.random(ctx, 5) < 0.3 {
            self.district = if styled {
                fract(k * 0.381_966 + 0.05)
            } else {
                self.random(ctx, 6)
            };
        }
        self.clear = 1.0;
    }

    fn set_theme(&mut self, ctx: &UpdateContext) {
        let player_colour = (p_at(ctx.params, P_PLAYER_COLOUR) + 0.5).max(0.0) as u32 == 1;
        let follow = player_colour && ctx.frame.accent.3 > 0.5;
        let rgb = if follow {
            ctx.frame.accent.xyz()
        } else {
            v3(
                p_at(ctx.params, P_THEME),
                p_at(ctx.params, P_THEME + 1),
                p_at(ctx.params, P_THEME + 2),
            )
        };
        let theme = rv_linear_to_oklab(rgb);
        let h = theme.2.atan2(theme.1);
        self.theme_ramp[0] = rv_oklab_to_linear(v3(0.12, 0.03 * h.cos(), 0.03 * h.sin()))
            .max(V3::ZERO)
            .extend(0.0);
        self.theme_ramp[1] = rv_oklab_to_linear(v3(0.36, 0.14 * h.cos(), 0.14 * h.sin()))
            .max(V3::ZERO)
            .extend(0.0);
        self.theme_ramp[2] = rv_oklab_to_linear(v3(0.62, 0.19 * h.cos(), 0.19 * h.sin()))
            .max(V3::ZERO)
            .extend(0.0);
        self.theme_ramp[3] = rv_oklab_to_linear(v3(0.95, 0.03 * h.cos(), 0.03 * h.sin()))
            .max(V3::ZERO)
            .extend(0.0);
    }

    fn fill_rows(&mut self, ctx: &UpdateContext) {
        let r0 = (self.pos.2 / UNIT).floor() - 1.0;
        self.row0 = r0;
        for i in 0..ROWS {
            let n = r0 + i as f32;
            for k in 0..2usize {
                let s = k as f32 * 2.0 - 1.0;
                let row = i * 2 + k;
                self.row_sign[row] = self.sign_of(n, s, ctx.params);
                self.row_shop[row] = v4(
                    wall_x(n, s),
                    self.furniture(n, s, ctx.params),
                    if self.awning_on(n, s, ctx.params) {
                        1.0
                    } else {
                        0.0
                    },
                    if self.pole_on(n) { 1.0 } else { 0.0 },
                );
                self.row_front[row] = v4(
                    first_row(n, s),
                    rows_of(n, s),
                    height_of(s as i32, n),
                    front_kind(n, s),
                );
            }
            for k in 0..3usize {
                for j in 0..2usize {
                    let m = self.person_in_row(n, k as f32, j as f32, ctx.frame.song);
                    let mut who = self.person(m, k as f32, ctx);
                    if (who.1 / UNIT).floor() != n {
                        who = V4::default();
                    }
                    self.row_people[i * 6 + k * 2 + j] = who;
                }
            }
        }

        let sign_sat = p_at(ctx.params, P_SIGN_SATURATION);
        let section = i_at(ctx.inputs, IN_SECTION);
        let light_row0 = r0 - 2.0;
        self.m0_base = (light_row0 * UNIT - 2.1).div_euclid(2.0 * UNIT);

        for i in 0..LIGHT_ROWS {
            let n = light_row0 + i as f32;
            for k in 0..2usize {
                let s = k as f32 * 2.0 - 1.0;
                let idx = i * 2 + k;
                let shop_col = shop_colour(n, s, self.district, sign_sat);
                self.light_shop[idx] = shop_col.extend(wall_x(n, s));
                let sign_col = sign_colour(n, s, self.district, self.dark, section, sign_sat);
                self.light_sign_col[idx] = sign_col.extend(0.0);
                self.light_sign_geom[idx] = self.sign_of(n, s, ctx.params);
            }
        }

        for j in 0..LIGHT_STRINGS {
            let m = self.m0_base + j as f32;
            if string_on(m) {
                self.light_string[j] = lantern_colour(m).extend(string_y_base(m));
            } else {
                self.light_string[j] = v4(0.0, 0.0, 0.0, -1.0);
            }
        }
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        let t = ctx.frame.time;
        if ctx.frame.first {
            let cruise = p_at(ctx.params, P_CRUISE);
            self.vel = cruise;
            self.vtarget = cruise;
            self.lens = 1.0;
            self.ring_gap = 0.5;
            self.district = self.song_random(ctx, 7);
            self.cuts = ctx.shot.cuts;
            self.cut(ctx);
            self.clear = 0.0;
            self.pos.2 += cruise * ctx.shot.age * if self.hero.3 > 0.5 { 0.2 } else { 1.0 };
            if self.pos.2 > 4000.0 {
                self.pos.2 -= 3000.0;
            }
        }

        let beat = i_at(ctx.inputs, IN_BEAT);
        let weight = ctx.music.beat_weight();
        let audible = i_at(ctx.inputs, IN_AUDIBLE);
        let pace = i_at(ctx.inputs, IN_PACE).max(1e-3);
        let heard = beat > 0.5 && audible > 0.3;
        let beat_s = 0.667 / pace;
        if heard {
            self.changes += audible * ctx.music.hits.max(1) as f32;
            self.ring_gap = (t - self.ring_time).min(2.0);
            self.ring_time = t;
        }

        let followed = i_at(ctx.inputs, IN_TICK) > 0.5;
        if followed || (heard && t - self.sway_time > 2.0 * beat_s) {
            // Push once, but preserve left/right parity across skipped frames.
            self.sway_n += if followed {
                ctx.music.beats.max(1) as f32
            } else {
                1.0
            };
            self.sway_time = t;
            self.sway_v += p_at(ctx.params, P_SWING)
                * 6.0
                * if followed { weight } else { 0.6 }
                * if fract(self.sway_n * 0.5) < 0.25 {
                    1.0
                } else {
                    -1.0
                };
        }
        self.sway_v += (-36.0 * self.sway - 3.0 * self.sway_v) * dt;
        self.sway += self.sway_v * dt;

        let scroll_rate = 1.5 * pace * audible;
        self.scroll_t =
            0.6 * scroll_rate + (self.scroll_t - 0.6 * scroll_rate) * (-dt / SCROLL_EASE).exp();
        if followed || (heard && t - self.scroll_time > 0.9 * beat_s) {
            self.scroll_t += 0.4 * audible / SCROLL_EASE;
            self.scroll_time = t;
        }
        self.scroll_v += (self.scroll_t - self.scroll_v) * (1.0 - (-dt / 0.1).exp());
        self.scroll = (self.scroll + self.scroll_v * dt) % 4096.0;

        self.signal = 1.0 - i_at(ctx.inputs, IN_SIGNAL);
        let drive = i_at(ctx.inputs, IN_DRIVE);
        self.dark = p_at(ctx.params, P_DARK_QUIET) * (1.0 - drive).max(0.0).powf(1.5);

        let mut rising = 0.0f32;
        let cue_in = i_at(ctx.inputs, IN_CUE_IN);
        if cue_in >= 0.0 && i_at(ctx.inputs, IN_NEXT_ENERGY) > drive + 0.1 {
            let bar_seconds =
                60.0 * i_at(ctx.inputs, IN_METER) / i_at(ctx.inputs, IN_TEMPO).max(1.0);
            let ramp = (1.0 - cue_in / (p_at(ctx.params, P_BUILD_BARS).max(0.25) * bar_seconds))
                .clamp(0.0, 1.0);
            rising = ramp * ramp;
        }

        self.clear *= (-dt / 0.12).exp();
        if ctx.shot.cuts != self.cuts {
            self.cuts = ctx.shot.cuts;
            self.cut(ctx);
        }

        let up = ((self.eye.max(0.1) / 3.0).ln() / 15.0f32.ln()).clamp(0.0, 1.0);
        let swing_lo = mix(0.5, 0.6, up);
        let swing_hi = mix(1.3, 1.1, up);
        let by_energy = mix(
            1.0,
            mix(swing_lo, swing_hi, i_at(ctx.inputs, IN_ENERGY)),
            p_at(ctx.params, P_ENERGY_SPEED),
        );
        let slow = pace * by_energy * mix(0.2, 1.0, audible);
        let cruise = mix(
            p_at(ctx.params, P_CRUISE),
            p_at(ctx.params, P_CRUISE_HIGH),
            up,
        ) * slow;
        let push = p_at(ctx.params, P_PUSH) * mix(1.0, 1.0 / 3.0, up) * slow;
        self.vtarget = cruise
            + (self.vtarget - cruise) * (-dt / p_at(ctx.params, P_EASE).max(1e-3)).exp()
            + beat * push * weight;
        self.vel +=
            (self.vtarget - self.vel) * (1.0 - (-dt / p_at(ctx.params, P_ACCEL).max(1e-3)).exp());
        self.pos.2 += dt * self.vel * if self.hero.3 > 0.5 { 0.2 } else { 1.0 };
        if self.pos.2 > 4000.0 {
            self.pos.2 -= 3000.0;
        }

        self.pos.0 = self.lat;
        self.pos.1 = self.eye;
        self.yaw = self.yaw_base + 0.01 * (ctx.frame.song * 0.17).sin();
        self.pitch = self.pitch_base + 0.008 * (ctx.frame.song * 0.13).sin();
        self.roll = ctx.shot.roll;
        self.lens = 1.0 - 0.25 * p_at(ctx.params, P_BUILD) * rising;

        self.set_theme(ctx);
        self.fill_rows(ctx);

        self.colour = if ctx.look.prev == 1 {
            1.0 - ctx.look.mix
        } else {
            0.0
        } + if ctx.look.to == 1 { ctx.look.mix } else { 0.0 };

        if ctx.post.len() > 1 {
            ctx.post[1] = i_at(ctx.inputs, IN_BLOOM) * mix(0.7, 1.0, self.colour);
        }
        if ctx.post.len() > 4 {
            ctx.post[4] = 0.0012 * p_at(ctx.params, P_CHROMA);
        }
        if !ctx.post.is_empty() {
            ctx.post[0] = p_at(ctx.params, P_EXPOSURE);
        }

        self.to_state_vec()
    }

    fn to_state_vec(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(3012);
        // 0..24: scalars + hero
        out.extend_from_slice(&[self.pos.0, self.pos.1, self.pos.2, self.yaw]);
        out.extend_from_slice(&[self.pitch, self.roll, self.lens, self.view]);
        out.extend_from_slice(&[self.ring_time, self.ring_gap, self.sway, self.scroll]);
        out.extend_from_slice(&[self.clear, self.dark, self.changes, self.district]);
        out.extend_from_slice(&[self.signal, self.colour, self.row0, self.m0_base]);
        out.extend_from_slice(&[self.hero.0, self.hero.1, self.hero.2, self.hero.3]);
        // 24..40: theme_ramp[4]
        for r in &self.theme_ramp {
            out.extend_from_slice(&[r.0, r.1, r.2, r.3]);
        }
        // 40..264: row_sign[56] and 264..488: row_shop[56]. The street's hit
        // search reads these rows from `uHead` and its shading reads them from
        // the state texture, so they are written as the texture holds them.
        for v in self.row_sign.iter().chain(&self.row_shop) {
            out.extend_from_slice(&[
                rv_float24(v.0),
                rv_float24(v.1),
                rv_float24(v.2),
                rv_float24(v.3),
            ]);
        }
        // 488..712: row_front[56]
        for v in &self.row_front {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 712..1384: row_people[168]
        for v in &self.row_people {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 1384..1748: word_table[91] (c0, c1, c2, c3)
        for &code in &WORD_CODES {
            let c0 = code & 0xff;
            let c1 = (code >> 8) & 0xff;
            let c2 = (code >> 16) & 0xff;
            let c3 = (code >> 24) & 0xff;
            out.extend_from_slice(&[c0 as f32, c1 as f32, c2 as f32, c3 as f32]);
        }
        // 1748..2132: light_shop[96] = [shopCol.rgb, wall_x]
        for v in &self.light_shop {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 2132..2516: light_sign_col[96] = [signCol.rgb, 0.0]
        for v in &self.light_sign_col {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 2516..2900: light_sign_geom[96] = [sg.xyzw]
        for v in &self.light_sign_geom {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 2900..3012: light_string[28] = [lanternCol.rgb, on ? y_base : -1.0]
        for v in &self.light_string {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        debug_assert_eq!(out.len(), 3012);
        out
    }
}

#[cfg(test)]
mod tests {
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::rv::rv_float24;
    use crate::scene::{DeviceTier, FrameInput, Scene};
    use std::time::Instant;

    #[test]
    fn neon_street_manifest_and_120_frames() {
        let b = builtin::find("Neon Street").expect("Neon Street scene");
        let mut scene = Scene::load_from(b.source, 48000).unwrap();
        let rhythm = Rhythm::default();
        let mut last_state = Vec::new();
        let mut last_post = Vec::new();

        for i in 0..120 {
            let t = i as f64 / 60.0;
            let step = scene.step(
                &FrameInput {
                    time: t,
                    rhythm: &rhythm,
                    chart: None,
                    song: (t, true),
                    song_chart: None,
                    song_seed: Some(0x1234_5678),
                    accent: Some([0.3, 0.6, 0.9]),
                    resolution: [1280.0, 720.0],
                    covers_count: 0,
                    wall: Instant::now(),
                    local_time: None,
                    cover_bytes: None,
                    tier: DeviceTier::T3,
                },
                1.0,
            );
            assert_eq!(
                step.params.len(),
                55,
                "unexpected neon-street param float count"
            );
            assert_eq!(
                step.state.len(),
                3012,
                "unexpected neon-street state float count"
            );
            assert!(
                step.state.iter().all(|v| v.is_finite()),
                "frame {i} non-finite"
            );
            if i == 119 {
                last_state = step.state;
                last_post = step.post;
            }
        }
        assert!(last_state.iter().any(|&v| v != 0.0));
        assert!(last_post.len() >= 5);
        assert!((last_post[4] - 0.0012).abs() < 1e-6);

        // The hit search reads the sign and shop rows (40..488) from `uHead`
        // while the shading reads them from the state texture; both copies
        // only match when the rows are written as Float24 holds them.
        let rows = &last_state[40..488];
        assert!(rows.iter().any(|&v| v != v.round()), "rows hold fractions");
        for (i, &v) in rows.iter().enumerate() {
            assert_eq!(rv_float24(v), v, "state float {} is not Float24", 40 + i);
        }

        // Verify m0_base and the 4-float aligned light/sheen/string tables (1748..3012).
        let row0 = last_state[18];
        let expected_m0_base = ((row0 - 2.0) * super::UNIT - 2.1).div_euclid(2.0 * super::UNIT);
        assert_eq!(last_state[19], expected_m0_base);
        for chunk in last_state[1748..2132].as_chunks::<4>().0 {
            assert!(chunk[3] >= super::HALF, "wall_x must be >= HALF");
        }
        for chunk in last_state[2132..2516].as_chunks::<4>().0 {
            assert_eq!(chunk[3], 0.0, "light_sign_col padding must be 0.0");
        }
        for chunk in last_state[2900..3012].as_chunks::<4>().0 {
            assert!(
                chunk[3] == -1.0 || chunk[3] >= 5.2,
                "light_string w must be -1.0 or y_base >= 5.2, got {}",
                chunk[3]
            );
        }
    }
}
