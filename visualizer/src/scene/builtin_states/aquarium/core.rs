//! Core deterministic math, noise, color ramps, sprite primitives, and shared
//! data contracts for the Aquarium built-in visualizer scene.
//!
//! Ported 1:1 from `e1_core.js` and the shared rock/sprite helpers of `e2_props.js`.

#![allow(dead_code)]

/// 4x4 Bayer ordered-dithering threshold matrix (`0..15`).
pub const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// Shared RGB light tint constants from `e2_props.js`.
pub const LIGHT_WARM: [u8; 3] = [255, 190, 110];
pub const LIGHT_GOLD: [u8; 3] = [255, 214, 120];
pub const LIGHT_TEAL: [u8; 3] = [90, 255, 220];
pub const LIGHT_PINK: [u8; 3] = [255, 120, 210];

// ---------------------------------------------------------------------------
// Shared enums
// ---------------------------------------------------------------------------

/// The 10 aquarium biomes in exact `BIOMES` table order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BiomeId {
    Meadow = 0,
    Reef = 1,
    Kelp = 2,
    Cave = 3,
    Vents = 4,
    Ruins = 5,
    Zen = 6,
    Wreck = 7,
    Abyss = 8,
    Toon = 9,
}

impl BiomeId {
    pub const COUNT: usize = 10;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Meadow,
        Self::Reef,
        Self::Kelp,
        Self::Cave,
        Self::Vents,
        Self::Ruins,
        Self::Zen,
        Self::Wreck,
        Self::Abyss,
        Self::Toon,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(i: usize) -> Self {
        Self::ALL[i % Self::COUNT]
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Meadow => "meadow",
            Self::Reef => "reef",
            Self::Kelp => "kelp",
            Self::Cave => "cave",
            Self::Vents => "vents",
            Self::Ruins => "ruins",
            Self::Zen => "zen",
            Self::Wreck => "wreck",
            Self::Abyss => "abyss",
            Self::Toon => "toon",
        }
    }
}

/// The 11 light-gradient ramps in exact `GRADS` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GradId {
    Lamp = 0,
    Gold = 1,
    Ember = 2,
    Berry = 3,
    Bio = 4,
    Rose = 5,
    Crystal = 6,
    Moss = 7,
    Lure = 8,
    Cold = 9,
    Coral = 10,
}

impl GradId {
    pub const COUNT: usize = 11;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Lamp,
        Self::Gold,
        Self::Ember,
        Self::Berry,
        Self::Bio,
        Self::Rose,
        Self::Crystal,
        Self::Moss,
        Self::Lure,
        Self::Cold,
        Self::Coral,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// The 6 geological rock weathering archetypes in `GEO`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GeoKind {
    Boulder = 0,
    Tor = 1,
    Ledge = 2,
    Basalt = 3,
    Pillow = 4,
    Hoodoo = 5,
}

/// The 11 procedural swaying plant / benthic fixture types (`pl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PlantKind {
    Anem = 0,
    Berry = 1,
    Eels = 2,
    Grass = 3,
    Kelp = 4,
    Leaf = 5,
    Moss = 6,
    Stem = 7,
    Stone = 8,
    Tube = 9,
    Vine = 10,
}

/// The 10 jellyfish morphological archetypes in `JELLY_KINDS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum JellyKind {
    Moon = 0,
    Barrel = 1,
    Nettle = 2,
    Egg = 3,
    Comb = 4,
    Blue = 5,
    Lantern = 6,
    Cap = 7,
    Saucer = 8,
    Lion = 9,
}

impl JellyKind {
    pub const COUNT: usize = 10;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Moon,
        Self::Barrel,
        Self::Nettle,
        Self::Egg,
        Self::Comb,
        Self::Blue,
        Self::Lantern,
        Self::Cap,
        Self::Saucer,
        Self::Lion,
    ];
}

/// The 14 special / hero creature types (4 benthic/hover + 10 swimmers).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SpecialKind {
    Crab = 0,
    Snail = 1,
    Octopus = 2,
    Seahorse = 3,
    Jelly = 4,
    Turtle = 5,
    Manta = 6,
    Sub = 7,
    Serpent = 8,
    Squid = 9,
    Cuttle = 10,
    Nautilus = 11,
    Mola = 12,
    Whale = 13,
}

/// The 4 time-of-day presets in `TOD`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TodMode {
    Day = 0,
    Dusk = 1,
    Night = 2,
    Dawn = 3,
}

// ---------------------------------------------------------------------------
// Shared sprite & light contracts
// ---------------------------------------------------------------------------

/// Color target for a sprite light source (either a named gradient or RGB).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightColor {
    Grad(GradId),
    Rgb([u8; 3]),
}

impl LightColor {
    #[inline]
    pub fn to_grad(self) -> GradId {
        match self {
            Self::Grad(g) => g,
            Self::Rgb(rgb) => grad_for(rgb),
        }
    }
}

/// Point-light descriptor attached to a sprite (`s.lights`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightSpec {
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub c: LightColor,
    pub i: f64,
    pub night: bool,
    pub flick: bool,
    pub pulse: bool,
}

impl LightSpec {
    #[inline]
    pub const fn new(x: f64, y: f64, r: f64, c: LightColor, i: f64) -> Self {
        Self {
            x,
            y,
            r,
            c,
            i,
            night: false,
            flick: false,
            pulse: false,
        }
    }
}

/// Swinging hanging-lamp descriptor attached to glass-bottle houses (`s.hang`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HangSpec {
    pub x: i32,
    pub y0: i32,
    pub y1: i32,
    pub day: u32,
    pub night: [u32; 3],
    pub rope: [u32; 3],
    pub shade: u32,
}

/// Aggregated emissive cell emitted by `glow_pts` for `spriteGlow`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowPt {
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub g: GradId,
    pub w: f64,
}

/// Pixel-art sprite buffer matching the JS `Spr(w, h)` contract.
///
/// Pixel colors in `px` and `npx` are packed little-endian `0xAABBGGRR`
/// (`0` = transparent).
#[derive(Clone, Debug)]
pub struct Spr {
    pub w: usize,
    pub h: usize,
    pub ax: i32,
    pub ay: i32,
    pub px: Vec<u32>,
    /// Emissive intensity per pixel (`0..=255`).
    pub lit: Option<Vec<u8>>,
    /// Translucent fin / jellyfish alpha per pixel (`0..=255`).
    pub fa: Option<Vec<u8>>,
    /// Glass / bottle per-pixel alpha (`0..=255`).
    pub al: Option<Vec<u8>>,
    /// Optional night-time replacement color per pixel (`0xAABBGGRR`, `0` = none).
    pub npx: Option<Vec<u32>>,
    /// Vertical center line for creature sprites.
    pub cy: Option<i32>,
    /// Marks jellyfish sprites for extra translucent fog treatment.
    pub jelly: bool,
    /// Optional vent/chimney mouth coordinate `(x, y)` in sprite space.
    pub top: Option<(i32, i32)>,
    /// Point lights emitted by this sprite.
    pub lights: Vec<LightSpec>,
    /// Optional swinging hanging lamp drawn live inside a glass bottle.
    pub hang: Option<HangSpec>,
    /// Cached emissive glow clusters (`s._gp`).
    pub glow_pts: Option<Vec<GlowPt>>,
}

impl Spr {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            ax: (w >> 1) as i32,
            ay: h as i32,
            px: vec![0u32; w * h],
            lit: None,
            fa: None,
            al: None,
            npx: None,
            cy: None,
            jelly: false,
            top: None,
            lights: Vec::new(),
            hang: None,
            glow_pts: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Scalar helpers & PRNG
// ---------------------------------------------------------------------------

#[inline]
pub fn clamp(v: f64, a: f64, b: f64) -> f64 {
    if v < a {
        a
    } else if v > b {
        b
    } else {
        v
    }
}

#[inline]
pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline]
pub fn sstep(a: f64, b: f64, x: f64) -> f64 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn bayer(x: usize, y: usize) -> f64 {
    (f64::from(BAYER[(x & 3) + ((y & 3) << 2)]) + 0.5) / 16.0
}

/// Mulberry32 PRNG matching JS `RNG(seed)` bit-for-bit.
#[derive(Clone, Copy, Debug)]
pub struct Rng {
    a: u32,
}

impl Rng {
    #[inline]
    pub const fn new(seed: u32) -> Self {
        Self { a: seed }
    }

    #[inline]
    pub fn next(&mut self) -> f64 {
        self.a = self.a.wrapping_add(0x6D2B_79F5);
        let mut t = (self.a ^ (self.a >> 15)).wrapping_mul(1 | self.a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    #[inline]
    pub fn r(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }

    #[inline]
    pub fn ri(&mut self, lo: i32, hi: i32) -> i32 {
        (f64::from(lo) + f64::from(hi - lo + 1) * self.next()).floor() as i32
    }

    #[inline]
    pub fn pick<'a, T>(&mut self, arr: &'a [T]) -> &'a T {
        let idx = (self.next() * arr.len() as f64).floor() as usize;
        &arr[idx.min(arr.len().saturating_sub(1))]
    }

    #[inline]
    pub fn chance(&mut self, p: f64) -> bool {
        self.next() < p
    }
}

// ---------------------------------------------------------------------------
// Hash & value noise (bit-exact with e1_core.js)
// ---------------------------------------------------------------------------

#[inline]
pub fn hash2(x: i32, y: i32, s: u32) -> f64 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263))
        .wrapping_add(s.wrapping_mul(982_451_653));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    f64::from(h) / 4_294_967_296.0
}

#[inline]
pub fn vn1(x: f64, s: u32) -> f64 {
    let fl = x.floor();
    let i = fl as i32;
    let f = x - fl;
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash2(i, 0, s);
    let b = hash2(i.wrapping_add(1), 0, s);
    a + (b - a) * u
}

pub fn fbm1(x: f64, s: u32, oct: u32) -> f64 {
    let o = if oct == 0 { 4 } else { oct };
    let mut v = 0.0;
    let mut a = 0.5;
    let mut f = 1.0;
    let mut n = 0.0;
    for k in 0..o {
        v += a * vn1(x * f, s.wrapping_add(k.wrapping_mul(31)));
        n += a;
        f *= 2.03;
        a *= 0.5;
    }
    v / n
}

pub fn ridge1(x: f64, s: u32, oct: u32) -> f64 {
    let o = if oct == 0 { 4 } else { oct };
    let mut v = 0.0;
    let mut a = 0.55;
    let mut f = 1.0;
    let mut n = 0.0;
    for k in 0..o {
        let r = 1.0 - (vn1(x * f, s.wrapping_add(k.wrapping_mul(13))) * 2.0 - 1.0).abs();
        v += a * r * r;
        n += a;
        f *= 2.1;
        a *= 0.5;
    }
    v / n
}

#[inline]
pub fn vn2(x: f64, y: f64, s: u32) -> f64 {
    let fx0 = x.floor();
    let fy0 = y.floor();
    let ix = fx0 as i32;
    let iy = fy0 as i32;
    let fx = x - fx0;
    let fy = y - fy0;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy, s);
    let b = hash2(ix.wrapping_add(1), iy, s);
    let c = hash2(ix, iy.wrapping_add(1), s);
    let d = hash2(ix.wrapping_add(1), iy.wrapping_add(1), s);
    lerp(lerp(a, b, ux), lerp(c, d, ux), uy)
}

// ---------------------------------------------------------------------------
// Packed color & ramps (little-endian 0xAABBGGRR)
// ---------------------------------------------------------------------------

#[inline]
pub fn pk(r: i32, g: i32, b: i32) -> u32 {
    0xFF00_0000
        | ((b.clamp(0, 255) as u32) << 16)
        | ((g.clamp(0, 255) as u32) << 8)
        | (r.clamp(0, 255) as u32)
}

#[inline]
pub const fn unpk(c: u32) -> (u8, u8, u8) {
    (
        (c & 255) as u8,
        ((c >> 8) & 255) as u8,
        ((c >> 16) & 255) as u8,
    )
}

#[inline]
pub const fn rgb_arr(c: u32) -> [u8; 3] {
    let (r, g, b) = unpk(c);
    [r, g, b]
}

#[inline]
pub fn hex(s: &str) -> u32 {
    let stripped = s.strip_prefix('#').unwrap_or(s);
    let v = u32::from_str_radix(stripped, 16).unwrap_or(0);
    pk(
        ((v >> 16) & 255) as i32,
        ((v >> 8) & 255) as i32,
        (v & 255) as i32,
    )
}

#[inline]
pub fn mixc(a: u32, b: u32, t: f64) -> u32 {
    let (r1, g1, b1) = unpk(a);
    let (r2, g2, b2) = unpk(b);
    pk(
        lerp(f64::from(r1), f64::from(r2), t) as i32,
        lerp(f64::from(g1), f64::from(g2), t) as i32,
        lerp(f64::from(b1), f64::from(b2), t) as i32,
    )
}

#[inline]
pub fn dark_mul(c: u32, k: f64) -> u32 {
    let (r, g, b) = unpk(c);
    pk(
        (f64::from(r) * k) as i32,
        (f64::from(g) * k) as i32,
        (f64::from(b) * k) as i32,
    )
}

pub fn hsl(h: f64, s: f64, l: f64) -> u32 {
    let h = h.rem_euclid(360.0) / 360.0;
    let s = clamp(s, 0.0, 1.0);
    let l = clamp(l, 0.0, 1.0);
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let f = |t: f64| {
        let t = (t + 1.0).rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    pk(
        (f(h + 1.0 / 3.0) * 255.0) as i32,
        (f(h) * 255.0) as i32,
        (f(h - 1.0 / 3.0) * 255.0) as i32,
    )
}

/// Pixel-art color ramp with hue-shifting shadows toward blue-violet and
/// highlights toward warm yellow (`shift = 1.0`).
#[inline]
pub fn ramp(h: f64, s: f64, l: f64, n: usize, spread: f64) -> Vec<u32> {
    ramp_shift(h, s, l, n, spread, 1.0)
}

/// Pixel-art color ramp with explicit `spread` and hue `shift`.
pub fn ramp_shift(h: f64, s: f64, l: f64, n: usize, spread: f64, shift: f64) -> Vec<u32> {
    let n = if n == 0 { 5 } else { n };
    let mut out = Vec::with_capacity(n);
    let dark = 245.0;
    let warm = 52.0;
    let toward = |a: f64, b: f64, k: f64| {
        let d = (b - a + 540.0).rem_euclid(360.0) - 180.0;
        a + d * k
    };
    for i in 0..n {
        let t = if n == 1 {
            0.0
        } else {
            i as f64 / (n - 1) as f64 - 0.5
        };
        let hh = if t < 0.0 {
            toward(h, dark, -t * 0.55 * shift)
        } else {
            toward(h, warm, t * 0.4 * shift)
        };
        let ss = s * (1.0 - t.abs() * 0.35) + if t < 0.0 { 0.05 } else { 0.0 };
        out.push(hsl(hh, ss, l + t * spread));
    }
    out
}

/// Match an RGB color to the closest light gradient (`gradFor` in `e6_render.js`).
pub fn grad_for(c: [u8; 3]) -> GradId {
    let r = f64::from(c[0]);
    let g = f64::from(c[1]);
    let b = f64::from(c[2]);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let mut h = 0.0;
    if mx > mn {
        if (mx - r).abs() < f64::EPSILON {
            h = ((g - b) / (mx - mn) + 6.0).rem_euclid(6.0);
        } else if (mx - g).abs() < f64::EPSILON {
            h = (b - r) / (mx - mn) + 2.0;
        } else {
            h = (r - g) / (mx - mn) + 4.0;
        }
    }
    h *= 60.0;
    let sat = if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
    if sat < 0.25 {
        GradId::Cold
    } else if !(12.0..345.0).contains(&h) {
        GradId::Coral
    } else if h < 28.0 {
        GradId::Ember
    } else if h < 40.0 {
        GradId::Lamp
    } else if h < 62.0 {
        GradId::Gold
    } else if h < 165.0 {
        GradId::Moss
    } else if h < 200.0 {
        GradId::Bio
    } else if h < 235.0 {
        GradId::Lure
    } else if h < 290.0 {
        GradId::Crystal
    } else {
        GradId::Rose
    }
}

/// Extract grouped emissive light points from a sprite (`glowPts` in `e6_render.js`).
pub fn glow_pts(s: &Spr) -> Vec<GlowPt> {
    let Some(lit) = s.lit.as_deref() else {
        return Vec::new();
    };
    let mut raw: Vec<(f64, f64, usize, GradId)> = Vec::new();
    let w = s.w;
    let h = s.h;
    const CELL: usize = 4;
    let mut cy = 0;
    while cy < h {
        let mut cx = 0;
        while cx < w {
            let mut n = 0usize;
            let mut sx = 0.0;
            let mut sy = 0.0;
            let mut r = 0.0;
            let mut g = 0.0;
            let mut b = 0.0;
            for y in cy..h.min(cy + CELL) {
                for x in cx..w.min(cx + CELL) {
                    let i = y * w + x;
                    if lit[i] >= 90 && s.px[i] != 0 {
                        n += 1;
                        sx += x as f64;
                        sy += y as f64;
                        let (pr, pg, pb) = unpk(s.px[i]);
                        r += f64::from(pr);
                        g += f64::from(pg);
                        b += f64::from(pb);
                    }
                }
            }
            if n > 0 {
                let nf = n as f64;
                let grad = grad_for([
                    (r / nf).round() as u8,
                    (g / nf).round() as u8,
                    (b / nf).round() as u8,
                ]);
                raw.push((sx / nf + 0.5, sy / nf + 0.5, n, grad));
            }
            cx += CELL;
        }
        cy += CELL;
    }
    let scale = if raw.len() > 12 { 0.32 } else { 0.5 };
    raw.into_iter()
        .map(|(x, y, n, g)| GlowPt {
            x,
            y,
            r: 5.0 + (n as f64).sqrt() * 1.7,
            g,
            w: (n as f64 / 6.0).min(1.0) * scale,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Sprite mask & shading helpers (`e1_core.js` + `e2_props.js` + `e3_fish.js`)
// ---------------------------------------------------------------------------

/// Options for [`shade_mask`].
#[derive(Clone, Debug)]
pub struct ShadeOpts {
    pub cap: i32,
    pub bias: f64,
    pub tex: f64,
    pub seed: u32,
    pub outline: bool,
    pub flat: bool,
    pub flat_top: bool,
    pub emis: Option<Vec<u8>>,
}

impl Default for ShadeOpts {
    fn default() -> Self {
        Self {
            cap: 7,
            bias: 0.0,
            tex: 0.0,
            seed: 1,
            outline: true,
            flat: false,
            flat_top: false,
            emis: None,
        }
    }
}

/// Shade a material mask (`0` = empty, `k` = `ramps[k - 1]`).
pub fn shade_mask(mask: &[u8], w: usize, h: usize, ramps: &[&[u32]], opts: ShadeOpts) -> Spr {
    let mut s = Spr::new(w, h);
    let cap = if opts.cap <= 0 { 7 } else { opts.cap };
    let seed = if opts.seed == 0 { 1 } else { opts.seed };
    let wi = w as i32;
    let hi = h as i32;

    let dist = |x: i32, y: i32, dx: i32, dy: i32| -> i32 {
        let mut d = 0;
        let mut xx = x;
        let mut yy = y;
        while d < cap {
            xx += dx;
            yy += dy;
            if xx < 0
                || yy < 0
                || xx >= wi
                || yy >= hi
                || mask[(yy as usize) * w + (xx as usize)] == 0
            {
                break;
            }
            d += 1;
        }
        d + 1
    };

    for y in 0..h {
        for x in 0..w {
            let m = mask[y * w + x];
            if m == 0 {
                continue;
            }
            let rp = ramps[(m - 1) as usize];
            let n = rp.len();
            let xi = x as i32;
            let yi = y as i32;
            let du = dist(xi, yi, 0, -1);
            let dd = dist(xi, yi, 0, 1);
            let dl = dist(xi, yi, -1, 0);
            let dr = dist(xi, yi, 1, 0);
            let ny = f64::from(dd - du) / f64::from(dd + du);
            let nx = f64::from(dr - dl) / f64::from(dl + dr);
            let mut v = 0.5 + 0.36 * ny + 0.16 * nx + opts.bias;
            if opts.tex != 0.0 {
                v += (hash2(xi, yi, seed) - 0.5) * opts.tex;
            }
            if opts.flat {
                v = 0.55 + opts.bias + if opts.flat_top && du == 1 { 0.2 } else { 0.0 };
            }
            if opts.outline {
                if dd == 1 {
                    v -= 0.22;
                }
                if dr == 1 {
                    v -= 0.06;
                }
                if du == 1 {
                    v += 0.1;
                }
            }
            let idx = (v * n as f64 + (bayer(x, y) - 0.5) * 0.85).floor() as isize;
            let clamped = idx.clamp(0, n as isize - 1) as usize;
            s.px[y * w + x] = rp[clamped];
        }
    }
    if let Some(emis) = opts.emis {
        s.lit = Some(emis);
    }
    s
}

/// Fill an ellipse `(cx, cy, rx, ry)` into `mask` with value `v`.
#[allow(clippy::too_many_arguments)]
pub fn mask_disc(mask: &mut [u8], w: usize, h: usize, cx: f64, cy: f64, rx: f64, ry: f64, v: u8) {
    let y0 = (cy - ry).floor() as i32;
    let y1 = (cy + ry).ceil() as i32;
    let x0 = (cx - rx).floor() as i32;
    let x1 = (cx + rx).ceil() as i32;
    let wi = w as i32;
    let hi = h as i32;
    for y in y0..=y1 {
        if y < 0 || y >= hi {
            continue;
        }
        for x in x0..=x1 {
            if x < 0 || x >= wi {
                continue;
            }
            let dx = (f64::from(x) + 0.5 - cx) / rx;
            let dy = (f64::from(y) + 0.5 - cy) / ry;
            if dx * dx + dy * dy <= 1.0 {
                mask[(y as usize) * w + (x as usize)] = v;
            }
        }
    }
}

/// Draw a thick line segment into `mask` with value `v`.
#[allow(clippy::too_many_arguments)]
pub fn mask_line(
    mask: &mut [u8],
    w: usize,
    h: usize,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    th: f64,
    v: u8,
) {
    let n = (x1 - x0).hypot(y1 - y0).ceil().max(1.0) as usize;
    let nf = n as f64;
    let wi = w as i32;
    let hi = h as i32;
    for i in 0..=n {
        let x = x0 + (x1 - x0) * (i as f64) / nf;
        let y = y0 + (y1 - y0) * (i as f64) / nf;
        if th <= 1.0 {
            let xi = x.round() as i32;
            let yi = y.round() as i32;
            if xi >= 0 && yi >= 0 && xi < wi && yi < hi {
                mask[(yi as usize) * w + (xi as usize)] = v;
            }
        } else {
            mask_disc(mask, w, h, x, y, th * 0.5, th * 0.5, v);
        }
    }
}

/// Horizontally mirror a sprite and all of its auxiliary channels and lights.
pub fn flip_spr(s: &Spr) -> Spr {
    let w = s.w;
    let h = s.h;
    let mut f = Spr::new(w, h);
    f.ax = w as i32 - s.ax;
    f.ay = s.ay;
    for y in 0..h {
        for x in 0..w {
            f.px[y * w + x] = s.px[y * w + w - 1 - x];
        }
    }
    if let Some(src) = &s.lit {
        let mut dst = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                dst[y * w + x] = src[y * w + w - 1 - x];
            }
        }
        f.lit = Some(dst);
    }
    if let Some(src) = &s.fa {
        let mut dst = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                dst[y * w + x] = src[y * w + w - 1 - x];
            }
        }
        f.fa = Some(dst);
    }
    if let Some(src) = &s.al {
        let mut dst = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                dst[y * w + x] = src[y * w + w - 1 - x];
            }
        }
        f.al = Some(dst);
    }
    if let Some(src) = &s.npx {
        let mut dst = vec![0u32; w * h];
        for y in 0..h {
            for x in 0..w {
                dst[y * w + x] = src[y * w + w - 1 - x];
            }
        }
        f.npx = Some(dst);
    }
    f.jelly = s.jelly;
    f.cy = s.cy;
    f.top = s.top.map(|(tx, ty)| (w as i32 - 1 - tx, ty));
    f.lights = s
        .lights
        .iter()
        .map(|l| {
            let mut nl = *l;
            nl.x = (w as f64 - 1.0) - l.x;
            nl
        })
        .collect();
    f
}

/// Add a 1-pixel exterior outline around a sprite (cartoon style).
pub fn outline_spr(s: &Spr, col: u32) -> Spr {
    let w = s.w + 2;
    let h = s.h + 2;
    let mut o = Spr::new(w, h);
    o.ax = s.ax + 1;
    o.ay = s.ay + 1;
    for y in 0..s.h {
        for x in 0..s.w {
            o.px[(y + 1) * w + x + 1] = s.px[y * s.w + x];
        }
    }
    if let Some(src) = &s.lit {
        let mut dst = vec![0u8; w * h];
        for y in 0..s.h {
            for x in 0..s.w {
                dst[(y + 1) * w + x + 1] = src[y * s.w + x];
            }
        }
        o.lit = Some(dst);
    }
    let src = o.px.clone();
    let wi = w as i32;
    let hi = h as i32;
    for y in 0..h {
        for x in 0..w {
            if src[y * w + x] != 0 {
                continue;
            }
            let mut near = false;
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let xx = x as i32 + dx;
                let yy = y as i32 + dy;
                if xx >= 0
                    && yy >= 0
                    && xx < wi
                    && yy < hi
                    && src[(yy as usize) * w + (xx as usize)] != 0
                {
                    near = true;
                    break;
                }
            }
            if near {
                o.px[y * w + x] = col;
            }
        }
    }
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
    o
}

/// 4x4 supersampled coverage mask (`ssMask` in `e3_fish.js`).
pub fn ss_mask<F: Fn(f64, f64) -> u8>(w: usize, h: usize, f: F) -> Vec<u8> {
    let mut m = vec![0u8; w * h];
    let mut cnt = [0u8; 8];
    for y in 0..h {
        for x in 0..w {
            cnt.fill(0);
            let mut tot = 0u8;
            for j in 0..4 {
                let sy = y as f64 + (j as f64 + 0.5) / 4.0;
                for i in 0..4 {
                    let sx = x as f64 + (i as f64 + 0.5) / 4.0;
                    let id = f(sx, sy);
                    if id != 0 && (id as usize) < 8 {
                        cnt[id as usize] += 1;
                        tot += 1;
                    }
                }
            }
            if tot < 8 {
                continue;
            }
            let mut best = 0usize;
            for k in 1..8 {
                if cnt[k] > cnt[best] {
                    best = k;
                }
            }
            m[y * w + x] = best as u8;
        }
    }
    m
}

/// Point-in-polygon ray-casting test (`inPolyP` in `e3_fish.js`).
pub fn in_poly(x: f64, y: f64, poly: &[[f64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let [xi, yi] = poly[i];
        let [xj, yj] = poly[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Sample a quadratic Bezier curve from `a` via control `c` to `b` in `n` steps.
pub fn bez(pts: &mut Vec<[f64; 2]>, a: [f64; 2], c: [f64; 2], b: [f64; 2], n: usize) {
    let nf = n.max(1) as f64;
    for i in 0..=n {
        let t = i as f64 / nf;
        let u = 1.0 - t;
        pts.push([
            u * u * a[0] + 2.0 * u * t * c[0] + t * t * b[0],
            u * u * a[1] + 2.0 * u * t * c[1] + t * t * b[1],
        ]);
    }
}

/// Euclidean distance from `(x, y)` to segment `(ax, ay)-(bx, by)`.
#[inline]
pub fn seg_d(x: f64, y: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        clamp(((x - ax) * dx + (y - ay) * dy) / len2, 0.0, 1.0)
    } else {
        0.0
    };
    (x - ax - dx * t).hypot(y - ay - dy * t)
}

/// Morphological opening with a round brush of radius `r` (`solidMask` in `e2_props.js`).
///
/// The bottom edge (`y >= h`) is treated as solid ground so the rock foot is never eaten.
pub fn solid_mask(mask: &mut [u8], w: usize, h: usize, r: f64) {
    if w == 0 || h == 0 {
        return;
    }
    let rr = r.ceil() as i32;
    let r2 = r * r + 0.01;
    // Precompute exact horizontal half-width for each dy in -rr..=rr.
    let mut spans: Vec<(i32, i32)> = Vec::with_capacity((2 * rr + 1).max(0) as usize);
    for dy in -rr..=rr {
        let rem = r2 - f64::from(dy * dy);
        if rem >= 0.0 {
            let hx = rem.sqrt().floor() as i32;
            spans.push((dy, hx));
        }
    }
    let wi = w as i32;
    let hi = h as i32;
    let n = w * h;
    let mut er = vec![0u8; n];
    for y in 0..h {
        let yi = y as i32;
        let row = y * w;
        for x in 0..w {
            if mask[row + x] == 0 {
                continue;
            }
            let xi = x as i32;
            let mut ok = 1u8;
            for &(dy, hx) in &spans {
                if xi - hx < 0 || xi + hx >= wi {
                    ok = 0;
                    break;
                }
                let ny = yi + dy;
                if ny >= hi {
                    continue;
                }
                if ny < 0 {
                    ok = 0;
                    break;
                }
                let nrow = (ny as usize) * w;
                let x0 = (xi - hx) as usize;
                let x1 = (xi + hx) as usize;
                if mask[nrow + x0..=nrow + x1].contains(&0) {
                    ok = 0;
                    break;
                }
            }
            er[row + x] = ok;
        }
    }
    // Symmetric disc dilation: stamp horizontal spans from each eroded pixel.
    let mut dil = vec![0u8; n];
    for y in 0..h {
        let yi = y as i32;
        let row = y * w;
        for x in 0..w {
            if er[row + x] == 0 {
                continue;
            }
            let xi = x as i32;
            for &(dy, hx) in &spans {
                let ny = yi + dy;
                if ny < 0 || ny >= hi {
                    continue;
                }
                let x0 = (xi - hx).max(0) as usize;
                let x1 = (xi + hx).min(wi - 1) as usize;
                if x0 <= x1 {
                    let nrow = (ny as usize) * w;
                    dil[nrow + x0..=nrow + x1].fill(1);
                }
            }
        }
    }
    for i in 0..n {
        if dil[i] == 0 {
            mask[i] = 0;
        }
    }
}

/// Options for [`geo_shade`].
#[derive(Clone, Copy, Debug)]
pub struct GeoShadeOpts<'a> {
    pub seed: u32,
    pub tex: f64,
    pub mottle: f64,
    pub moss: Option<&'a [u32]>,
}

impl Default for GeoShadeOpts<'_> {
    fn default() -> Self {
        Self {
            seed: 1,
            tex: 0.16,
            mottle: 0.14,
            moss: None,
        }
    }
}

/// Shade a geological rock height-field `z_buf` (`geoShade` in `e2_props.js`).
pub fn geo_shade(
    w: usize,
    h: usize,
    z_buf: &[f64],
    tone: Option<&[f64]>,
    rp: &[u32],
    opts: GeoShadeOpts<'_>,
) -> Spr {
    let mut s = Spr::new(w, h);
    let n = rp.len();
    let seed = if opts.seed == 0 { 1 } else { opts.seed };
    let wi = w as i32;
    let hi = h as i32;

    let ln = (0.5_f64 * 0.5 + 0.72 * 0.72 + 0.55 * 0.55).sqrt();
    let lx = -0.5 / ln;
    let ly = -0.72 / ln;
    let lz = 0.55 / ln;

    let at = |x: i32, y: i32, z: f64| -> f64 {
        if y >= hi {
            return z;
        }
        if x < 0 || x >= wi || y < 0 {
            return z * 0.35;
        }
        let v = z_buf[(y as usize) * w + (x as usize)];
        if v > 0.0 { v } else { z * 0.35 }
    };

    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let z = z_buf[i];
            if z <= 0.0 {
                continue;
            }
            let xi = x as i32;
            let yi = y as i32;
            let zl = at(xi - 1, yi, z);
            let zr = at(xi + 1, yi, z);
            let zu = at(xi, yi - 1, z);
            let zd = at(xi, yi + 1, z);
            let gx = (zr - zl) * 0.85;
            let gy = (zd - zu) * 0.85;
            let nn = (gx * gx + gy * gy + 1.0).sqrt();
            let nx = -gx / nn;
            let ny = -gy / nn;
            let nz = 1.0 / nn;
            let mut v = 0.06 + 1.05 * (nx * lx + ny * ly + nz * lz).max(0.0) - 0.08;
            let lap = (zl + zr + zu + zd) * 0.25 - z;
            if lap > 0.15 {
                v -= ((lap - 0.15) * 0.22).min(0.32);
            }
            if y + 2 >= h {
                v -= 0.06;
            }
            let tv = tone.map_or(0.0, |t| t[i]);
            v += tv * 0.11 + (hash2(xi, yi, seed) - 0.5) * opts.tex;
            v += (vn2(x as f64 * 0.25, y as f64 * 0.25, seed.wrapping_add(3)) - 0.5) * opts.mottle;
            let d = (bayer(x, y) - 0.5) * 0.8;
            if let Some(moss) = opts.moss {
                let mn = moss.len();
                if ny < -0.35
                    && vn2(x as f64 * 0.22, y as f64 * 0.3, seed.wrapping_add(9))
                        + (-ny - 0.35) * 0.6
                        > 0.62
                {
                    let idx = (v * mn as f64 + d).floor() as isize;
                    s.px[i] = moss[idx.clamp(0, mn as isize - 1) as usize];
                    continue;
                }
            }
            let idx = (v * n as f64 + d).floor() as isize;
            s.px[i] = rp[idx.clamp(0, n as isize - 1) as usize];
        }
    }
    s
}

/// Add a domed superellipse lump into a rock height field (`geoLump` in `e2_props.js`).
#[allow(clippy::too_many_arguments)]
pub fn geo_lump(
    z_buf: &mut [f64],
    w: usize,
    h: usize,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    rz: f64,
    p: f64,
    seed: u32,
    rough: f64,
    mut tone: Option<&mut [f64]>,
    tv: f64,
) {
    let x0 = (cx - rx - 1.0).floor().max(0.0) as usize;
    let x1 = ((cx + rx + 1.0).ceil() as isize).min(w as isize - 1);
    let y0 = (cy - ry - 1.0).floor().max(0.0) as usize;
    let y1 = ((cy + ry + 1.0).ceil() as isize).min(h as isize - 1);
    if x1 < 0 || y1 < 0 {
        return;
    }
    let x1 = x1 as usize;
    let y1 = y1 as usize;
    let inv_rx = 1.0 / rx;
    let inv_ry = 1.0 / ry;
    let inv_p = 1.0 / p;
    let max_wob = 1.0 + rough.abs() * 0.75;
    let max_dp = max_wob.powf(p);
    let s1 = seed.wrapping_add(1);
    let s2 = seed.wrapping_add(2);
    let rough_half = rough * 0.5;
    let rough_z = rough * 2.0;

    for y in y0..=y1 {
        let yf = y as f64;
        let dy = (yf + 0.5 - cy) * inv_ry;
        let dy2 = dy * dy;
        let dy_p = dy.abs().powf(p);
        if dy_p >= max_dp {
            continue;
        }
        let row = y * w;
        for x in x0..=x1 {
            let dx = (x as f64 + 0.5 - cx) * inv_rx;
            let dp = dx.abs().powf(p) + dy_p;
            if dp >= max_dp {
                continue;
            }
            let r2 = dx * dx + dy2;
            let (ca, sa) = if r2 > 0.0 {
                let inv_r = r2.sqrt().recip();
                (dx * inv_r, dy * inv_r)
            } else {
                (1.0, 0.0)
            };
            let wob = 1.0
                + rough * (vn2(ca * 1.3 + 9.0, sa * 1.3 + 9.0, seed) - 0.5)
                + rough_half * (vn2(ca * 3.0 + 4.0, sa * 3.0 + 4.0, s1) - 0.5);
            let d = dp.powf(inv_p) / wob;
            if d >= 1.0 {
                continue;
            }
            let z = rz * (1.0 - d.powf(p)).powf(inv_p)
                + (vn2(x as f64 * 0.35, yf * 0.35, s2) - 0.5) * rough_z;
            let i = row + x;
            if z > z_buf[i] {
                z_buf[i] = z.max(0.2);
                if let Some(t) = tone.as_deref_mut() {
                    t[i] = tv;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64, label: &str) {
        assert!(
            (actual - expected).abs() < 1e-12,
            "{label}: got {actual:.17}, expected {expected:.17}"
        );
    }

    #[test]
    fn golden_rng_vectors() {
        let mut rng = Rng::new(123_456);
        let expected = [
            0.38233304349705577,
            0.7972629074938595,
            0.9965302373748273,
            0.16001168475486338,
            0.20857197884470224,
            0.23283709771931171,
            0.4750134914647788,
            0.6079998253844678,
        ];
        for (idx, exp) in expected.into_iter().enumerate() {
            assert_close(rng.next(), exp, &format!("rng[{idx}]"));
        }
    }

    #[test]
    fn golden_hash2_vectors() {
        let cases = [
            ((0, 0, 1), 0.7121342315804213),
            ((13, -7, 99), 0.11730313394218683),
            ((1024, 512, 77), 0.8341380145866424),
            ((-5, 42, 3), 0.17227242677472532),
        ];
        for ((x, y, s), exp) in cases {
            assert_close(hash2(x, y, s), exp, &format!("hash2({x},{y},{s})"));
        }
    }

    #[test]
    fn golden_noise_vectors() {
        let xs = [0.25, 1.75, -3.4, 42.1];
        let exp_vn1 = [
            0.5318857753954944,
            0.16793326720653567,
            0.1419019730519503,
            0.37177859236765703,
        ];
        let exp_fbm1 = [
            0.5814937997292017,
            0.26231881182257377,
            0.21427599873656095,
            0.36226893636973745,
        ];
        let exp_ridge1 = [
            0.5808353299123525,
            0.2515937333763905,
            0.3601537411377365,
            0.543156553725699,
        ];
        for i in 0..xs.len() {
            assert_close(vn1(xs[i], 17), exp_vn1[i], &format!("vn1[{i}]"));
            assert_close(fbm1(xs[i], 17, 4), exp_fbm1[i], &format!("fbm1[{i}]"));
            assert_close(ridge1(xs[i], 17, 4), exp_ridge1[i], &format!("ridge1[{i}]"));
        }

        let vn2_cases = [
            ((0.3, 0.7, 5), 0.8147068631076961),
            ((-1.2, 4.8, 13), 0.7062701968764812),
            ((12.5, 9.1, 77), 0.3816919810413382),
        ];
        for ((x, y, s), exp) in vn2_cases {
            assert_close(vn2(x, y, s), exp, &format!("vn2({x},{y},{s})"));
        }
    }

    #[test]
    fn golden_hsl_and_ramp_vectors() {
        let hsl_cases = [
            ((0.0, 0.8, 0.5), 4_279_835_109u32),
            ((195.0, 0.65, 0.45), 4_290_615_336u32),
            ((330.0, 0.55, 0.62), 4_288_571_603u32),
            ((45.0, 0.9, 0.58), 4_281_582_836u32),
        ];
        for ((h, s, l), exp) in hsl_cases {
            assert_eq!(hsl(h, s, l), exp, "hsl({h},{s},{l})");
        }

        let got = ramp(32.0, 0.25, 0.5, 5, 0.42);
        assert_eq!(
            got,
            vec![
                4_282_136_412u32,
                4_282_930_048,
                4_284_449_183,
                4_286_815_665,
                4_289_050_820,
            ]
        );
    }

    #[test]
    fn sprite_helpers_preserve_contract() {
        let mut mask = vec![0u8; 16 * 16];
        mask_disc(&mut mask, 16, 16, 8.0, 8.0, 5.0, 5.0, 1);
        let rp = ramp(200.0, 0.5, 0.5, 5, 0.4);
        let mut s = shade_mask(&mask, 16, 16, &[&rp], ShadeOpts::default());
        s.lights.push(LightSpec::new(
            4.0,
            6.0,
            12.0,
            LightColor::Grad(GradId::Bio),
            0.8,
        ));
        assert!(s.px.iter().any(|&p| p != 0));
        let flipped = flip_spr(&s);
        assert_eq!(flipped.lights[0].x, 11.0);
        let outlined = outline_spr(&s, pk(10, 10, 20));
        assert_eq!((outlined.w, outlined.h), (18, 18));
        assert_eq!((outlined.lights[0].x, outlined.lights[0].y), (5.0, 7.0));
    }
}
