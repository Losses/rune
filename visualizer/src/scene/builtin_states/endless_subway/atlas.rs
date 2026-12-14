//! Procedural 1024x2048 RGBA8 sprite atlas for the Endless Subway scene.
//!
//! Faithfully ports `buildAtlas`, `metroMap`, `stationThings`, `plantSprites`,
//! `rootSprites`, `shroomSprites`, and `clockSprite` from `subway-loop-v12.html`.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

#[cfg(test)]
use super::glyphs::draw_ascii_clipped;
use super::glyphs::{
    PixelFont, TextAlign, TextBaseline, draw_ascii_aligned, draw_ascii_in_font, draw_text_aligned,
    draw_text_in_font, measure_ink_size, measure_ink_size_in_font,
};
use super::world::AtlasRects;

pub const ATLAS_W: usize = 1024;
pub const ATLAS_H: usize = 2048;

pub struct Atlas {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub rects: HashMap<&'static str, [u32; 4]>,
    pub adblank_uv: [f32; 4],
    pub cap_uv: [[f32; 4]; 4],
}

impl AtlasRects for Atlas {
    fn rect(&self, name: &str) -> Option<[u32; 4]> {
        self.rects.get(name).copied()
    }

    fn size(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }
}

impl Atlas {
    pub fn build() -> Self {
        let mut rgba = vec![0u8; ATLAS_W * ATLAS_H * 4];
        let mut rects = HashMap::with_capacity(96);
        let mut packer = Packer::new();
        let mut cv = Canvas::new(&mut rgba, ATLAS_W, ATLAS_H);

        build_signs(&mut cv, &mut packer, &mut rects);
        build_boards(&mut cv, &mut packer, &mut rects);
        build_vending_and_lockers(&mut cv, &mut packer, &mut rects);
        build_facilities(&mut cv, &mut packer, &mut rects);
        for (k, &map_name) in MAP_NAMES.iter().enumerate() {
            let r = packer.alloc(&mut rects, map_name, 256, 128);
            build_metro_map(&mut cv, r, k);
        }
        build_ads_and_captions(&mut cv, &mut packer, &mut rects);
        build_station_things(&mut cv, &mut packer, &mut rects);
        build_plant_sprites(&mut cv, &mut packer, &mut rects);
        build_root_sprites(&mut cv, &mut packer, &mut rects);
        build_shroom_sprites(&mut cv, &mut packer, &mut rects);
        build_clock_sprite(&mut cv, &mut packer, &mut rects);

        let to_uv = |name: &str| -> [f32; 4] {
            match rects.get(name) {
                Some(&[x, y, w, h]) => [
                    (x as f32 + 0.5) / ATLAS_W as f32,
                    (y as f32 + 0.5) / ATLAS_H as f32,
                    (w as f32 - 1.0).max(0.0) / ATLAS_W as f32,
                    (h as f32 - 1.0).max(0.0) / ATLAS_H as f32,
                ],
                None => [0.0; 4],
            }
        };
        let adblank_uv = to_uv("adblank");
        let cap_uv = [to_uv("cap0"), to_uv("cap1"), to_uv("cap2"), to_uv("cap3")];

        Self {
            width: ATLAS_W,
            height: ATLAS_H,
            rgba,
            rects,
            adblank_uv,
            cap_uv,
        }
    }

    /// Nearest-neighbor sample in normalized `[0, 1]` UV coordinates (clamped to edge).
    #[inline(always)]
    pub fn sample_nearest(&self, u: f32, v: f32) -> [f32; 4] {
        const INV255: f32 = 1.0 / 255.0;
        let u = u.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        let ix = ((u * self.width as f32) as usize).min(self.width - 1);
        let iy = ((v * self.height as f32) as usize).min(self.height - 1);
        let idx = (iy * self.width + ix) * 4;
        [
            self.rgba[idx] as f32 * INV255,
            self.rgba[idx + 1] as f32 * INV255,
            self.rgba[idx + 2] as f32 * INV255,
            self.rgba[idx + 3] as f32 * INV255,
        ]
    }

    /// Normalized `[u0, v0, du, dv]` UV rectangle for a named sprite (with half-texel inset).
    #[inline]
    #[allow(dead_code)]
    pub fn rect_uv(&self, name: &str) -> [f32; 4] {
        match self.rects.get(name) {
            Some(&[x, y, w, h]) => [
                (x as f32 + 0.5) / self.width as f32,
                (y as f32 + 0.5) / self.height as f32,
                (w as f32 - 1.0).max(0.0) / self.width as f32,
                (h as f32 - 1.0).max(0.0) / self.height as f32,
            ],
            None => [0.0; 4],
        }
    }
}

// -----------------------------------------------------------------------------
//  Static data tables (strictly pure ASCII + Unicode codepoints)
// -----------------------------------------------------------------------------

const BAND_COLORS: [[u8; 4]; 5] = [
    rgb(0x2a, 0xa3, 0x9a),
    rgb(0xe8, 0x82, 0x3a),
    rgb(0x4f, 0x9a, 0x3d),
    rgb(0x8a, 0x5b, 0xb5),
    rgb(0x2f, 0x4f, 0x8f),
];

const STATIONS_JP: [&[u32]; 5] = [
    &[0x6C50, 0x898B, 0x53F0], // Shiomidai
    &[0x767D, 0x78C1, 0x6A4B], // Hakujibashi
    &[0x706F, 0x5F71, 0x753A], // Hokagecho
    &[0x74B0, 0x539F],         // Wahara
    &[0x93E1, 0x30F6, 0x4E18], // Kagamigaoka
];

const STATIONS_EN: [&str; 5] = [
    "SHIOMIDAI",
    "HAKUJIBASHI",
    "HOKAGECHO",
    "WAHARA",
    "KAGAMIGAOKA",
];

struct SignSpec {
    yellow: bool,
    jp: &'static [u32],
    en: &'static str,
    exit_badge: bool,
}

const SIGNS: [SignSpec; 9] = [
    SignSpec {
        yellow: false,
        jp: &[0x6539, 0x672D, 0x53E3],
        en: "Ticket Gates",
        exit_badge: false,
    },
    SignSpec {
        yellow: true,
        jp: &[0x897F, 0x53E3],
        en: "West Exit",
        exit_badge: true,
    },
    SignSpec {
        yellow: false,
        jp: &[0x4E57, 0x63DB],
        en: "Transfer",
        exit_badge: false,
    },
    SignSpec {
        yellow: false,
        jp: &[0x306E, 0x308A, 0x3070],
        en: "Platforms",
        exit_badge: false,
    },
    SignSpec {
        yellow: false,
        jp: &[0x304A, 0x624B, 0x6D17],
        en: "Toilets",
        exit_badge: false,
    },
    SignSpec {
        yellow: true,
        jp: &[0x5730, 0x4E0A],
        en: "To Street",
        exit_badge: true,
    },
    SignSpec {
        yellow: true,
        jp: &[0x6771, 0x53E3],
        en: "East Exit",
        exit_badge: true,
    },
    SignSpec {
        yellow: false,
        jp: &[0x9023, 0x7D61, 0x901A, 0x8DEF],
        en: "Concourse",
        exit_badge: false,
    },
    SignSpec {
        yellow: true,
        jp: &[0x5357, 0x53E3],
        en: "South Exit",
        exit_badge: true,
    },
];

const SIGN_NAMES: [[&str; 3]; 9] = [
    ["sign0U", "sign0L", "sign0R"],
    ["sign1U", "sign1L", "sign1R"],
    ["sign2U", "sign2L", "sign2R"],
    ["sign3U", "sign3L", "sign3R"],
    ["sign4U", "sign4L", "sign4R"],
    ["sign5U", "sign5L", "sign5R"],
    ["sign6U", "sign6L", "sign6R"],
    ["sign7U", "sign7L", "sign7R"],
    ["sign8U", "sign8L", "sign8R"],
];

const BOARD_NAMES: [&str; 5] = ["board0", "board1", "board2", "board3", "board4"];
const PILLAR_NAMES: [&str; 5] = ["pillar0", "pillar1", "pillar2", "pillar3", "pillar4"];
const VEND_NAMES: [&str; 3] = ["vend0", "vend1", "vend2"];
const LOCKER_NAMES: [&str; 2] = ["locker0", "locker1"];
const MAP_NAMES: [&str; 5] = ["map0", "map1", "map2", "map3", "map4"];
const BIN_NAMES: [&str; 3] = ["bin0", "bin1", "bin2"];
const SHOP_NAMES: [&str; 3] = ["shop0", "shop1", "shop2"];
const GRASS_NAMES: [&str; 3] = ["grass0", "grass1", "grass2"];
const FLOWER_NAMES: [&str; 3] = ["flower0", "flower1", "flower2"];
const TREE_NAMES: [&str; 2] = ["tree0", "tree1"];
const VINE_NAMES: [&str; 2] = ["vine0", "vine1"];
const ROOT_NAMES: [&str; 3] = ["root0", "root1", "root2"];
const ROOTTREE_NAMES: [&str; 2] = ["roottree0", "roottree1"];
const VEIN_NAMES: [&str; 2] = ["vein0", "vein1"];
const SHROOM_NAMES: [&str; 3] = ["shroom0", "shroom1", "shroom2"];
const CAP_NAMES: [&str; 4] = ["cap0", "cap1", "cap2", "cap3"];

const CAPTIONS_EN: [&str; 4] = ["NEW RELEASE", "NOW PLAYING", "LIVE TOUR", "ON SALE"];
const CAPTIONS_JP: [&[u32]; 4] = [
    &[0x65B0, 0x8B5C, 0x0020, 0x767A, 0x58F2, 0x4E2D],
    &[0x8A66, 0x8074, 0x3067, 0x304D, 0x307E, 0x3059],
    &[0x5168, 0x56FD, 0x30C4, 0x30A2, 0x30FC],
    &[0x30EC, 0x30B3, 0x30FC, 0x30C9, 0x5E97, 0x3067],
];

// -----------------------------------------------------------------------------
//  Color, PRNG, Shelf Packer, and 2D Software Canvas
// -----------------------------------------------------------------------------

#[inline]
const fn rgb(r: u8, g: u8, b: u8) -> [u8; 4] {
    [r, g, b, 255]
}

#[derive(Clone, Copy)]
struct Mulberry32(u32);

impl Mulberry32 {
    #[inline]
    fn new(seed: u32) -> Self {
        Self(seed)
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let mut t = (self.0 ^ (self.0 >> 15)).wrapping_mul(1 | self.0);
        t = (t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t))) ^ t;
        ((t ^ (t >> 14)) as f64 / 4_294_967_296.0) as f32
    }
}

struct Packer {
    sx: u32,
    sy: u32,
    sh: u32,
}

impl Packer {
    fn new() -> Self {
        Self {
            sx: 0,
            sy: 0,
            sh: 0,
        }
    }

    fn alloc(
        &mut self,
        rects: &mut HashMap<&'static str, [u32; 4]>,
        name: &'static str,
        w: u32,
        h: u32,
    ) -> [i32; 4] {
        if self.sx + w > ATLAS_W as u32 {
            self.sx = 0;
            self.sy += self.sh + 2;
            self.sh = 0;
        }
        let r = [self.sx, self.sy, w, h];
        rects.insert(name, r);
        self.sx += w + 2;
        self.sh = self.sh.max(h);
        [r[0] as i32, r[1] as i32, r[2] as i32, r[3] as i32]
    }
}

struct Canvas<'a> {
    buf: &'a mut [u8],
    w: usize,
    h: usize,
    clip: [i32; 4],
}

impl<'a> Canvas<'a> {
    fn new(buf: &'a mut [u8], w: usize, h: usize) -> Self {
        Self {
            buf,
            w,
            h,
            clip: [0, 0, w as i32, h as i32],
        }
    }

    fn set_clip(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.clip = [
            x.max(0),
            y.max(0),
            (x + w).min(self.w as i32),
            (y + h).min(self.h as i32),
        ];
    }

    fn reset_clip(&mut self) {
        self.clip = [0, 0, self.w as i32, self.h as i32];
    }

    #[inline]
    fn px(&mut self, x: i32, y: i32, c: [u8; 4]) {
        if x < self.clip[0] || x >= self.clip[2] || y < self.clip[1] || y >= self.clip[3] {
            return;
        }
        let idx = (y as usize * self.w + x as usize) * 4;
        self.buf[idx..idx + 4].copy_from_slice(&c);
    }

    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 4]) {
        let x0 = x.max(self.clip[0]);
        let y0 = y.max(self.clip[1]);
        let x1 = (x + w).min(self.clip[2]);
        let y1 = (y + h).min(self.clip[3]);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for py in y0..y1 {
            let row = py as usize * self.w;
            for px in x0..x1 {
                let idx = (row + px as usize) * 4;
                self.buf[idx..idx + 4].copy_from_slice(&c);
            }
        }
    }

    fn clear_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.rect(x, y, w, h, [0, 0, 0, 0]);
    }

    fn frame(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 4], t: i32) {
        self.rect(x, y, w, t, c);
        self.rect(x, y + h - t, w, t, c);
        self.rect(x, y, t, h, c);
        self.rect(x + w - t, y, t, h, c);
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, c: [u8; 4]) {
        let x0 = ((cx - r).floor() as i32).max(self.clip[0]);
        let y0 = ((cy - r).floor() as i32).max(self.clip[1]);
        let x1 = ((cx + r).ceil() as i32 + 1).min(self.clip[2]);
        let y1 = ((cy + r).ceil() as i32 + 1).min(self.clip[3]);
        let r2 = r * r;
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                if dx * dx + dy * dy <= r2 {
                    self.px(px, py, c);
                }
            }
        }
    }

    fn stroke_circle(&mut self, cx: f32, cy: f32, r: f32, lw: f32, c: [u8; 4]) {
        let half = lw * 0.5;
        let r_out = r + half;
        let r_in = (r - half).max(0.0);
        let r_out2 = r_out * r_out;
        let r_in2 = r_in * r_in;
        let x0 = ((cx - r_out).floor() as i32).max(self.clip[0]);
        let y0 = ((cy - r_out).floor() as i32).max(self.clip[1]);
        let x1 = ((cx + r_out).ceil() as i32 + 1).min(self.clip[2]);
        let y1 = ((cy + r_out).ceil() as i32 + 1).min(self.clip[3]);
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let d2 = dx * dx + dy * dy;
                if d2 <= r_out2 && d2 >= r_in2 {
                    self.px(px, py, c);
                }
            }
        }
    }

    fn fill_poly(&mut self, pts: &[(f32, f32)], c: [u8; 4]) {
        if pts.len() < 3 {
            return;
        }
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(_, py) in pts {
            min_y = min_y.min(py);
            max_y = max_y.max(py);
        }
        let y0 = (min_y.floor() as i32).max(self.clip[1]);
        let y1 = (max_y.ceil() as i32 + 1).min(self.clip[3]);
        let mut xs = Vec::with_capacity(pts.len());
        let n = pts.len();
        for py in y0..y1 {
            let sy = py as f32 + 0.5;
            xs.clear();
            for i in 0..n {
                let (x1, y1p) = pts[i];
                let (x2, y2p) = pts[(i + 1) % n];
                if (y1p <= sy && y2p > sy) || (y2p <= sy && y1p > sy) {
                    let t = (sy - y1p) / (y2p - y1p);
                    xs.push(x1 + t * (x2 - x1));
                }
            }
            xs.sort_by(|a, b| a.total_cmp(b));
            let mut k = 0;
            while k + 1 < xs.len() {
                let xa = (xs[k].floor() as i32).max(self.clip[0]);
                let xb = (xs[k + 1].ceil() as i32).min(self.clip[2]);
                for px in xa..xb {
                    let sx = px as f32 + 0.5;
                    if sx >= xs[k] && sx <= xs[k + 1] {
                        self.px(px, py, c);
                    }
                }
                k += 2;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stroke_segment(
        &mut self,
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        lw: f32,
        round_cap: bool,
        c: [u8; 4],
    ) {
        let half = lw * 0.5;
        let vx = bx - ax;
        let vy = by - ay;
        let len2 = vx * vx + vy * vy;
        let pad = half + 1.0;
        let x0 = ((ax.min(bx) - pad).floor() as i32).max(self.clip[0]);
        let y0 = ((ay.min(by) - pad).floor() as i32).max(self.clip[1]);
        let x1 = ((ax.max(bx) + pad).ceil() as i32 + 1).min(self.clip[2]);
        let y1 = ((ay.max(by) + pad).ceil() as i32 + 1).min(self.clip[3]);
        let half2 = half * half;
        if len2 < 1e-6 {
            if round_cap {
                self.fill_circle(ax, ay, half, c);
            }
            return;
        }
        let inv_len2 = 1.0 / len2;
        for py in y0..y1 {
            let sy = py as f32 + 0.5;
            for px in x0..x1 {
                let sx = px as f32 + 0.5;
                let t = ((sx - ax) * vx + (sy - ay) * vy) * inv_len2;
                if round_cap {
                    let tc = t.clamp(0.0, 1.0);
                    let dx = sx - (ax + vx * tc);
                    let dy = sy - (ay + vy * tc);
                    if dx * dx + dy * dy <= half2 {
                        self.px(px, py, c);
                    }
                } else if (0.0..=1.0).contains(&t) {
                    let dx = sx - (ax + vx * t);
                    let dy = sy - (ay + vy * t);
                    if dx * dx + dy * dy <= half2 {
                        self.px(px, py, c);
                    }
                }
            }
        }
    }

    fn stroke_polyline(&mut self, pts: &[(f32, f32)], lw: f32, round_cap: bool, c: [u8; 4]) {
        for w in pts.windows(2) {
            self.stroke_segment(w[0].0, w[0].1, w[1].0, w[1].1, lw, round_cap, c);
        }
    }

    /// Chunky pixel arrow matching JS `arrow(dir, x, y, s, c)`.
    /// `dir`: 0 = Up, 1 = Right, 2 = Down, 3 = Left.
    fn arrow(&mut self, dir: u8, x: i32, y: i32, s: i32, c: [u8; 4]) {
        let h = (s >> 1) as f32;
        let q = (s >> 2).max(2) as f32;
        let cx = x as f32 + h;
        let cy = y as f32 + h;
        let raw = [
            (0.0, -h),
            (h, 0.0),
            (q * 0.5 + 1.0, 0.0),
            (q * 0.5 + 1.0, h),
            (-q * 0.5 - 1.0, h),
            (-q * 0.5 - 1.0, 0.0),
            (-h, 0.0),
        ];
        let (sin_a, cos_a) = match dir {
            1 => (1.0f32, 0.0f32),
            2 => (0.0, -1.0),
            3 => (-1.0, 0.0),
            _ => (0.0, 1.0),
        };
        let mut pts = [(0.0f32, 0.0f32); 7];
        for (i, &(rx, ry)) in raw.iter().enumerate() {
            pts[i] = (cx + rx * cos_a - ry * sin_a, cy + rx * sin_a + ry * cos_a);
        }
        self.fill_poly(&pts, c);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_cps_centered(
        &mut self,
        cps: &[u32],
        x: i32,
        cy: i32,
        scale: i32,
        c: [u8; 4],
        align: TextAlign,
        max_w: i32,
    ) {
        draw_text_aligned(
            self.buf,
            self.w,
            self.h,
            self.clip,
            cps,
            x,
            cy,
            scale,
            c,
            align,
            TextBaseline::Middle,
            max_w,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn text_ascii_centered(
        &mut self,
        s: &str,
        x: i32,
        cy: i32,
        scale: i32,
        c: [u8; 4],
        align: TextAlign,
        max_w: i32,
    ) {
        draw_ascii_aligned(
            self.buf,
            self.w,
            self.h,
            self.clip,
            s,
            x,
            cy,
            scale,
            c,
            align,
            TextBaseline::Middle,
            max_w,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn text_cps_fusion8(
        &mut self,
        cps: &[u32],
        x: i32,
        cy: i32,
        scale: i32,
        c: [u8; 4],
        align: TextAlign,
        max_w: i32,
    ) {
        draw_text_in_font(
            self.buf,
            self.w,
            self.h,
            self.clip,
            PixelFont::Fusion8,
            cps,
            x,
            cy,
            scale,
            c,
            align,
            TextBaseline::Middle,
            max_w,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn text_ascii_fusion8(
        &mut self,
        s: &str,
        x: i32,
        cy: i32,
        scale: i32,
        c: [u8; 4],
        align: TextAlign,
        max_w: i32,
    ) {
        draw_ascii_in_font(
            self.buf,
            self.w,
            self.h,
            self.clip,
            PixelFont::Fusion8,
            s,
            x,
            cy,
            scale,
            c,
            align,
            TextBaseline::Middle,
            max_w,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn text_stack_fonts(
        &mut self,
        y0: i32,
        y1: i32,
        x: i32,
        align: TextAlign,
        max_w: i32,
        top_font: PixelFont,
        top_cps: &[u32],
        top_scale: i32,
        top_c: [u8; 4],
        bot_font: PixelFont,
        bot_cps: &[u32],
        bot_scale: i32,
        bot_c: [u8; 4],
        gap: i32,
    ) {
        let (_, h1) = measure_ink_size_in_font(top_font, top_cps, top_scale, max_w);
        let (_, h2) = measure_ink_size_in_font(bot_font, bot_cps, bot_scale, max_w);
        let total_h = h1 + gap + h2;
        let top_y = y0 + (y1 - y0 - total_h) / 2;
        draw_text_in_font(
            self.buf,
            self.w,
            self.h,
            self.clip,
            top_font,
            top_cps,
            x,
            top_y,
            top_scale,
            top_c,
            align,
            TextBaseline::Top,
            max_w,
        );
        draw_text_in_font(
            self.buf,
            self.w,
            self.h,
            self.clip,
            bot_font,
            bot_cps,
            x,
            top_y + h1 + gap,
            bot_scale,
            bot_c,
            align,
            TextBaseline::Top,
            max_w,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn text_stack_centered(
        &mut self,
        y0: i32,
        y1: i32,
        x: i32,
        align: TextAlign,
        max_w: i32,
        top_cps: &[u32],
        top_scale: i32,
        top_c: [u8; 4],
        bot_cps: &[u32],
        bot_scale: i32,
        bot_c: [u8; 4],
        gap: i32,
    ) {
        self.text_stack_fonts(
            y0,
            y1,
            x,
            align,
            max_w,
            PixelFont::Mplus10,
            top_cps,
            top_scale,
            top_c,
            PixelFont::Mplus10,
            bot_cps,
            bot_scale,
            bot_c,
            gap,
        );
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn text_ascii(
        &mut self,
        s: &str,
        x: i32,
        y: i32,
        px: i32,
        c: [u8; 4],
        align: TextAlign,
        max_w: i32,
    ) {
        draw_ascii_clipped(
            self.buf, self.w, self.h, self.clip, s, x, y, px, c, align, max_w,
        );
    }
}

fn ascii_to_cps(s: &str, out: &mut [u32; 64]) -> usize {
    let mut n = 0usize;
    for ch in s.chars() {
        if n >= out.len() {
            break;
        }
        out[n] = ch as u32;
        n += 1;
    }
    n
}

// -----------------------------------------------------------------------------
//  Hanging signs, platform sign, station boards, pillars, vending, lockers, facilities
// -----------------------------------------------------------------------------

fn build_signs(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    let exit_badge_cps = [0x51FAu32, 0x53E3];
    for (k, s) in SIGNS.iter().enumerate() {
        for (ad_i, &name) in SIGN_NAMES[k].iter().enumerate() {
            let [x, y, w, h] = packer.alloc(rects, name, 184, 40);
            let bg = if s.yellow {
                rgb(0xf2, 0xc2, 0x00)
            } else {
                rgb(0x1c, 0x27, 0x40)
            };
            let br = if s.yellow {
                rgb(0x8a, 0x6d, 0x00)
            } else {
                rgb(0x0c, 0x11, 0x1c)
            };
            let fg = if s.yellow {
                rgb(0x14, 0x14, 0x14)
            } else {
                rgb(0xf4, 0xf4, 0xf0)
            };
            cv.rect(x, y, w, h, bg);
            cv.frame(x, y, w, h, br, 2);
            let left = ad_i == 1;
            let ax = if left { x + 6 } else { x + w - 34 };
            let dir = match ad_i {
                0 => 0, // Up
                1 => 3, // Left
                _ => 1, // Right
            };
            cv.arrow(dir, ax, y + 6, 28, fg);
            if !s.yellow {
                let sx = if left { x + w - 10 } else { x + 2 };
                cv.rect(sx, y + 2, 8, h - 4, BAND_COLORS[k % 5]);
            }
            // In `subway-loop-v12.html`, `text()` pads glyphs by 2px inside its scratch canvas,
            // so non-left navy text clears the x+2..x+10 colored band cleanly.
            let tx = if left {
                x + 40
            } else if !s.yellow {
                x + 12
            } else {
                x + 8
            };
            if s.exit_badge {
                cv.rect(tx, y + 7, 34, 26, rgb(0x14, 0x14, 0x14));
                cv.text_cps_fusion8(
                    &exit_badge_cps,
                    tx + 17,
                    y + 20,
                    2,
                    rgb(0xf2, 0xc2, 0x00),
                    TextAlign::Center,
                    32,
                );
            }
            let tx2 = if s.exit_badge { tx + 40 } else { tx };
            let room = (if left { x + w - 12 } else { ax - 4 }) - tx2;
            let mut en_buf = [0u32; 64];
            let en_len = ascii_to_cps(s.en, &mut en_buf);
            cv.text_stack_fonts(
                y + 2,
                y + h - 2,
                tx2,
                TextAlign::Left,
                room,
                PixelFont::Mplus10,
                s.jp,
                2,
                fg,
                PixelFont::Fusion8,
                &en_buf[..en_len],
                2,
                fg,
                2,
            );
        }
    }

    // Platform sign
    let [x, y, w, h] = packer.alloc(rects, "platsign", 184, 40);
    let navy = rgb(0x1c, 0x27, 0x40);
    let off_white = rgb(0xf4, 0xf4, 0xf0);
    cv.rect(x, y, w, h, navy);
    cv.frame(x, y, w, h, rgb(0x0c, 0x11, 0x1c), 2);
    for (num, cx) in [("1", x + 22), ("2", x + w - 22)] {
        cv.fill_circle(cx as f32, (y + 20) as f32, 13.0, off_white);
        cv.text_ascii_centered(num, cx, y + 20, 2, navy, TextAlign::Center, 0);
    }
    let plat_jp = [0x306Eu32, 0x308A, 0x3070];
    let mut en_buf = [0u32; 64];
    let en_len = ascii_to_cps("Platforms", &mut en_buf);
    cv.text_stack_fonts(
        y + 2,
        y + h - 2,
        x + w / 2,
        TextAlign::Center,
        106,
        PixelFont::Mplus10,
        &plat_jp,
        2,
        off_white,
        PixelFont::Fusion8,
        &en_buf[..en_len],
        2,
        off_white,
        2,
    );
}

fn build_boards(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    for k in 0..STATIONS_JP.len() {
        let [x, y, w, h] = packer.alloc(rects, BOARD_NAMES[k], 256, 72);
        cv.rect(x, y, w, h, rgb(0xf3, 0xf2, 0xec));
        let bh = 18;
        cv.rect(x, y + h - bh, w, bh, BAND_COLORS[k]);
        cv.frame(x, y, w, h, rgb(0x2b, 0x2d, 0x31), 1);
        let mut en_buf = [0u32; 64];
        let en_len = ascii_to_cps(STATIONS_EN[k], &mut en_buf);
        cv.text_stack_centered(
            y + 1,
            y + h - bh,
            x + w / 2,
            TextAlign::Center,
            170,
            STATIONS_JP[k],
            3,
            rgb(0x15, 0x15, 0x15),
            &en_buf[..en_len],
            2,
            rgb(0x3a, 0x3a, 0x3a),
            3,
        );
        let prev = STATIONS_JP[(k + 4) % 5];
        let next = STATIONS_JP[(k + 1) % 5];
        let band_cy = y + h - bh + (bh - 1) / 2;
        let mut prev_buf = [0u32; 8];
        prev_buf[0] = 0x2190;
        prev_buf[1] = 0x0020;
        prev_buf[2..2 + prev.len()].copy_from_slice(prev);
        cv.text_cps_centered(
            &prev_buf[..2 + prev.len()],
            x + 8,
            band_cy,
            1,
            rgb(0xff, 0xff, 0xff),
            TextAlign::Left,
            114,
        );
        let mut next_buf = [0u32; 8];
        next_buf[..next.len()].copy_from_slice(next);
        next_buf[next.len()] = 0x0020;
        next_buf[next.len() + 1] = 0x2192;
        cv.text_cps_centered(
            &next_buf[..next.len() + 2],
            x + w - 8,
            band_cy,
            1,
            rgb(0xff, 0xff, 0xff),
            TextAlign::Right,
            114,
        );
        // Line badge
        cv.rect(x + 10, y + 10, 24, 24, rgb(0xff, 0xff, 0xff));
        cv.frame(x + 10, y + 10, 24, 24, BAND_COLORS[k], 3);
        let badge_cp = [75u32 + k as u32];
        cv.text_cps_centered(
            &badge_cp,
            x + 22,
            y + 22,
            2,
            rgb(0x15, 0x15, 0x15),
            TextAlign::Center,
            0,
        );

        let [px, py, pw, ph] = packer.alloc(rects, PILLAR_NAMES[k], 90, 32);
        cv.rect(px, py, pw, ph, rgb(0xf3, 0xf2, 0xec));
        cv.rect(px, py + ph - 5, pw, 5, BAND_COLORS[k]);
        cv.text_cps_centered(
            STATIONS_JP[k],
            px + pw / 2,
            py + (ph - 5) / 2,
            2,
            rgb(0x15, 0x15, 0x15),
            TextAlign::Center,
            84,
        );
    }
}

fn build_vending_and_lockers(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    const VEND_SPECS: [([u8; 4], [u8; 4], &[u32]); 3] = [
        (
            rgb(0xc4, 0x26, 0x2e),
            rgb(0xff, 0xe9, 0xe0),
            &[0x3064, 0x3081, 0x305F, 0x301C, 0x3044],
        ),
        (
            rgb(0x2d, 0x5f, 0xa8),
            rgb(0xe2, 0xee, 0xfc),
            &[0x3042, 0x3063, 0x305F, 0x304B, 0x301C, 0x3044],
        ),
        (
            rgb(0xdc, 0xdc, 0xd6),
            rgb(0xf2, 0xf2, 0xee),
            &[0x306E, 0x307F, 0x3082, 0x306E],
        ),
    ];
    const BOTTLES: [[u8; 4]; 9] = [
        rgb(0xe8, 0x42, 0x3b),
        rgb(0xf4, 0xcf, 0x3b),
        rgb(0x4f, 0x9a, 0x3d),
        rgb(0x3a, 0x8f, 0xd1),
        rgb(0xf0, 0x8a, 0x24),
        rgb(0x7b, 0x4f, 0xb0),
        rgb(0xd9, 0xd9, 0xd9),
        rgb(0x30, 0x30, 0x2e),
        rgb(0x9b, 0xd1, 0xe8),
    ];

    for (k, &(body, win, label)) in VEND_SPECS.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, VEND_NAMES[k], 96, 172);
        cv.rect(x, y, w, h, body);
        let hdr_bg = if k == 2 {
            rgb(0x3a, 0x8f, 0xd1)
        } else {
            rgb(0xff, 0xff, 0xff)
        };
        let hdr_fg = if k == 2 { rgb(0xff, 0xff, 0xff) } else { body };
        cv.rect(x + 4, y + 4, w - 8, 14, hdr_bg);
        cv.text_cps_centered(label, x + w / 2, y + 11, 1, hdr_fg, TextAlign::Center, 84);
        cv.rect(x + 6, y + 22, w - 12, 88, win);
        for r in 0..3i32 {
            for c in 0..6i32 {
                let bx = x + 9 + c * 13;
                let by = y + 26 + r * 28;
                let col =
                    BOTTLES[((k as i32 * 7 + r * 5 + c * 3 + r * c) as usize) % BOTTLES.len()];
                cv.rect(bx + 3, by, 5, 3, rgb(0xd8, 0xd8, 0xd8));
                cv.rect(bx + 1, by + 3, 9, 15, col);
                cv.rect(bx + 1, by + 8, 9, 4, rgb(0xff, 0xff, 0xff));
                cv.rect(bx, by + 20, 11, 4, rgb(0x22, 0x22, 0x22));
                let led = if (r + c) % 3 != 0 {
                    rgb(0x4c, 0xff, 0x7a)
                } else {
                    rgb(0xff, 0x5a, 0x4a)
                };
                cv.rect(bx + 4, by + 21, 3, 2, led);
            }
        }
        cv.rect(x + 6, y + 114, w - 12, 18, rgb(0x1d, 0x1d, 0x1d));
        cv.rect(x + 10, y + 118, 22, 9, rgb(0x5e, 0xf0, 0x8a));
        cv.text_ascii_fusion8(
            "120",
            x + 21,
            y + 122,
            1,
            rgb(0x00, 0x66, 0x33),
            TextAlign::Center,
            20,
        );
        cv.rect(x + w - 26, y + 117, 6, 12, rgb(0x77, 0x77, 0x77));
        cv.rect(x + w - 16, y + 117, 6, 12, rgb(0x77, 0x77, 0x77));
        cv.rect(x + 10, y + 140, w - 20, 22, rgb(0x11, 0x11, 0x11));
        cv.rect(x + 12, y + 142, w - 24, 4, rgb(0x33, 0x33, 0x33));
        cv.frame(x, y, w, h, rgb(0x15, 0x15, 0x15), 2);
    }

    // Small vending-side recycle bin
    {
        let [x, y, w, h] = packer.alloc(rects, "bin", 40, 82);
        cv.rect(x, y, w, h, rgb(0x9a, 0xa2, 0xa8));
        cv.rect(x + 6, y + 10, w - 12, 10, rgb(0x11, 0x11, 0x11));
        let lbl = [0x3073u32, 0x3093, 0x30FB, 0x7F36];
        cv.text_cps_centered(
            &lbl,
            x + w / 2,
            y + 36,
            1,
            rgb(0x1a, 0x1a, 0x1a),
            TextAlign::Center,
            36,
        );
        cv.rect(x, y + h - 8, w, 8, rgb(0x5a, 0x62, 0x68));
    }

    // Coin lockers (2 color variants)
    for (k, &name) in LOCKER_NAMES.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, name, 256, 182);
        let body = if k != 0 {
            rgb(0xc9, 0xb9, 0x8f)
        } else {
            rgb(0x7f, 0x8f, 0xa0)
        };
        let door_c = if k != 0 {
            rgb(0xd8, 0xca, 0xa4)
        } else {
            rgb(0x91, 0xa1, 0xb2)
        };
        let frame_c = if k != 0 {
            rgb(0x8d, 0x7f, 0x5a)
        } else {
            rgb(0x55, 0x62, 0x6f)
        };
        cv.rect(x, y, w, h, body);
        let cols = 8i32;
        let rows = 4i32;
        let cw = 30i32;
        let rh = 42i32;
        for r in 0..rows {
            for c in 0..cols {
                let dx = x + 8 + c * cw;
                let dy = y + 6 + r * (rh + 2);
                if c == 3 && r == 1 {
                    cv.rect(dx, dy, cw - 2, rh * 2 + 2, rgb(0x24, 0x26, 0x28));
                    cv.rect(dx + 4, dy + 6, cw - 10, 16, rgb(0x66, 0xd1, 0x8f));
                    cv.text_ascii_fusion8(
                        "PAY",
                        dx + 4 + (cw - 10) / 2,
                        dy + 14,
                        1,
                        rgb(0x00, 0x66, 0x33),
                        TextAlign::Center,
                        cw - 12,
                    );
                    cv.rect(dx + 5, dy + 30, cw - 12, 6, rgb(0x55, 0x55, 0x55));
                    continue;
                }
                if c == 3 && r == 2 {
                    continue;
                }
                cv.rect(dx, dy, cw - 2, rh, door_c);
                cv.frame(dx, dy, cw - 2, rh, frame_c, 1);
                cv.rect(dx + 3, dy + 3, 12, 9, rgb(0xf6, 0xf6, 0xf2));
                let num = format!("{}", r * cols + c + 1);
                cv.text_ascii_fusion8(
                    &num,
                    dx + 9,
                    dy + 7,
                    1,
                    rgb(0x22, 0x22, 0x22),
                    TextAlign::Center,
                    10,
                );
                cv.rect(dx + cw - 9, dy + rh / 2 - 4, 4, 8, rgb(0x3b, 0x3b, 0x3b));
                if (r * 3 + c * 5 + k as i32) % 7 == 0 {
                    cv.rect(dx + cw - 10, dy + rh / 2 - 6, 6, 3, rgb(0xe8, 0x42, 0x3b));
                }
            }
        }
        cv.frame(x, y, w, h, rgb(0x2b, 0x2d, 0x31), 2);
    }
}

fn build_facilities(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    // Staff door
    {
        let [x, y, w, h] = packer.alloc(rects, "door", 96, 208);
        cv.rect(x, y, w, h, rgb(0x8b, 0x97, 0xa0));
        cv.frame(x, y, w, h, rgb(0x4a, 0x54, 0x5c), 2);
        cv.rect(x + 30, y + 30, 36, 50, rgb(0x2c, 0x3a, 0x44));
        cv.rect(x + 32, y + 32, 32, 46, rgb(0x49, 0x5d, 0x6a));
        cv.rect(x + 34, y + 34, 10, 42, rgb(0x6c, 0x84, 0x94));
        cv.rect(x + 76, y + 104, 10, 4, rgb(0xd0, 0xd4, 0xd6));
        cv.rect(x + 80, y + 100, 4, 12, rgb(0x9a, 0xa0, 0xa4));
        for i in 0..6 {
            cv.rect(x + 20, y + 170 + i * 5, 56, 2, rgb(0x6f, 0x7a, 0x82));
        }
    }
    // Staff plate
    {
        let [x, y, w, h] = packer.alloc(rects, "staff", 96, 24);
        let red = rgb(0xc8, 0x30, 0x2c);
        cv.rect(x, y, w, h, rgb(0xf4, 0xf4, 0xf0));
        cv.frame(x, y, w, h, red, 2);
        let jp = [0x4FC2u32, 0x54E1, 0x5C02, 0x7528];
        cv.text_cps_fusion8(&jp, x + 20, y + h / 2, 1, red, TextAlign::Center, 36);
        cv.text_ascii_fusion8("STAFF", x + 67, y + h / 2, 2, red, TextAlign::Center, 52);
    }
    // Hydrant
    {
        let [x, y, w, h] = packer.alloc(rects, "hydrant", 60, 90);
        let red = rgb(0xc8, 0x30, 0x2c);
        cv.rect(x, y, w, h, red);
        cv.frame(x, y, w, h, rgb(0x7a, 0x16, 0x12), 2);
        cv.rect(x + 6, y + 6, w - 12, 18, rgb(0xf4, 0xf4, 0xf0));
        let jp = [0x6D88u32, 0x706B, 0x6813];
        cv.text_cps_centered(&jp, x + w / 2, y + 15, 1, red, TextAlign::Center, 46);
        cv.rect(x + 10, y + 32, w - 20, 40, rgb(0x6e, 0x14, 0x10));
        for i in 0..5 {
            cv.rect(x + 14, y + 36 + i * 7, w - 28, 3, rgb(0xe8, 0xe2, 0xd0));
        }
        cv.rect(x + w / 2 - 6, y + 76, 12, 8, rgb(0xf4, 0xcf, 0x3b));
    }
    // Vent
    {
        let [x, y, w, h] = packer.alloc(rects, "vent", 60, 30);
        cv.rect(x, y, w, h, rgb(0x8d, 0x92, 0x96));
        for i in 0..6 {
            cv.rect(x + 3, y + 3 + i * 4 + 1, w - 6, 2, rgb(0x2c, 0x2f, 0x31));
        }
        cv.frame(x, y, w, h, rgb(0x5b, 0x60, 0x64), 1);
    }
    // Toilets sign
    {
        let [x, y, w, h] = packer.alloc(rects, "toilet", 110, 36);
        cv.rect(x, y, w, h, rgb(0x1c, 0x27, 0x40));
        cv.frame(x, y, w, h, rgb(0x0c, 0x11, 0x1c), 2);
        // Man pictogram
        let blue = rgb(0x4a, 0x9e, 0xff);
        let mx = x + 6;
        cv.rect(mx + 3, y + 5, 6, 6, blue);
        cv.rect(mx + 1, y + 12, 10, 10, blue);
        cv.rect(mx + 2, y + 22, 3, 9, blue);
        cv.rect(mx + 7, y + 22, 3, 9, blue);
        // Woman pictogram
        let red = rgb(0xff, 0x6b, 0x6b);
        let wx = x + 22;
        cv.rect(wx + 3, y + 5, 6, 6, red);
        let skirt = [
            ((wx + 6) as f32, (y + 12) as f32),
            ((wx + 12) as f32, (y + 24) as f32),
            (wx as f32, (y + 24) as f32),
        ];
        cv.fill_poly(&skirt, red);
        cv.rect(wx + 3, y + 24, 2, 7, red);
        cv.rect(wx + 7, y + 24, 2, 7, red);
        let jp = [0x304Au32, 0x624B, 0x6D17];
        let mut en_buf = [0u32; 64];
        let en_len = ascii_to_cps("Toilets", &mut en_buf);
        let off_white = rgb(0xf4, 0xf4, 0xf0);
        cv.text_stack_fonts(
            y + 2,
            y + h - 2,
            x + 40,
            TextAlign::Left,
            66,
            PixelFont::Fusion8,
            &jp,
            2,
            off_white,
            PixelFont::Fusion8,
            &en_buf[..en_len],
            2,
            off_white,
            2,
        );
    }
    // Emergency exit pictogram
    {
        let [x, y, w, h] = packer.alloc(rects, "exit", 56, 20);
        let green = rgb(0x17, 0xa3, 0x4a);
        let c = rgb(0xf4, 0xff, 0xf6);
        cv.rect(x, y, w, h, green);
        cv.frame(x, y, w, h, rgb(0x0b, 0x5e, 0x2a), 1);
        cv.rect(x + 4, y + 3, 12, 14, c);
        cv.rect(x + 6, y + 5, 8, 10, green);
        cv.rect(x + 24, y + 3, 4, 4, c);
        cv.rect(x + 22, y + 7, 5, 5, c);
        cv.rect(x + 19, y + 12, 4, 2, c);
        cv.rect(x + 26, y + 11, 3, 4, c);
        cv.rect(x + 28, y + 14, 3, 2, c);
        cv.rect(x + 27, y + 7, 4, 2, c);
        cv.rect(x + 19, y + 8, 3, 2, c);
        cv.arrow(1, x + 36, y + 2, 16, c);
    }
    // Up-sign
    {
        let [x, y, w, h] = packer.alloc(rects, "up", 140, 40);
        let ink = rgb(0x14, 0x14, 0x14);
        cv.rect(x, y, w, h, rgb(0xf2, 0xc2, 0x00));
        cv.frame(x, y, w, h, rgb(0x8a, 0x6d, 0x00), 2);
        cv.arrow(0, x + 6, y + 6, 28, ink);
        let exit_jp = [0x51FAu32, 0x53E3, 0x0020, 0x5730, 0x4E0A, 0x3078];
        let mut en_buf = [0u32; 64];
        let en_len = ascii_to_cps("Way Out", &mut en_buf);
        cv.text_stack_fonts(
            y + 2,
            y + h - 2,
            x + 40,
            TextAlign::Left,
            96,
            PixelFont::Fusion8,
            &exit_jp,
            2,
            ink,
            PixelFont::Fusion8,
            &en_buf[..en_len],
            2,
            ink,
            2,
        );
    }
}

// -----------------------------------------------------------------------------
//  Minimalist metro route map generator (`metroMap`)
// -----------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum MapShape {
    Circle,
    Triangle,
    Square,
    Diamond,
    Pentagon,
    Star,
    Cross,
}

struct MapStation {
    gx: i32,
    gy: i32,
    shape: MapShape,
    lines: Vec<usize>,
}

struct MapLine {
    col: [u8; 4],
    path: Vec<usize>,
}

fn build_metro_map(cv: &mut Canvas<'_>, r: [i32; 4], k: usize) {
    let [x0, y0, w, h] = r;
    let mut rng = Mulberry32::new(9137u32.wrapping_add((k as u32).wrapping_mul(7717)));
    let bg = rgb(0xf3, 0xef, 0xe4);
    let river = rgb(0xb8, 0xd3, 0xe3);
    let ink = rgb(0x2a, 0x2a, 0x2a);
    let white = rgb(0xff, 0xff, 0xff);
    let red_pin = rgb(0xd8, 0x34, 0x2c);
    let cols = [
        rgb(0xe0, 0x47, 0x3e),
        rgb(0xf1, 0xb2, 0x2c),
        rgb(0x3a, 0x73, 0xc0),
        rgb(0x3c, 0x9e, 0x57),
        rgb(0x8c, 0x56, 0xb4),
        rgb(0xef, 0x8a, 0x37),
        rgb(0x35, 0xae, 0xbf),
    ];

    cv.set_clip(x0, y0, w, h);
    cv.rect(x0, y0, w, h, bg);

    let top = 18;
    let step = 12;
    let nx = (w - 16) / step;
    let ny = (h - top - 8) / step;
    let ox = x0 as f32 + (w - (nx - 1) * step) as f32 * 0.5;
    let oy = y0 as f32 + (top + 2) as f32 + ((h - top - 8) - (ny - 1) * step) as f32 * 0.5;
    let to_px = |gx: i32, gy: i32| -> (f32, f32) {
        (ox + gx as f32 * step as f32, oy + gy as f32 * step as f32)
    };

    // River: slow meander across the sheet in 8-direction pieces
    {
        let mut gy = 1 + (rng.next_f32() * (ny - 2) as f32).floor() as i32;
        let mut gx = -2;
        let mut pts = vec![to_px(gx, gy)];
        while gx < nx + 2 {
            let run = 2 + (rng.next_f32() * 3.0).floor() as i32;
            gx += run;
            pts.push(to_px(gx, gy));
            let dy = if rng.next_f32() < 0.5 { -1 } else { 1 };
            let delta = 1 + (rng.next_f32() * 2.0).floor() as i32;
            let ny_pos = (gy + dy * delta).clamp(1, ny - 2);
            let d = (ny_pos - gy).abs();
            gx += d;
            gy = ny_pos;
            pts.push(to_px(gx, gy));
        }
        cv.stroke_polyline(&pts, 9.0, true, river);
    }

    // Lattice stations, Chebyshev distance >= 2
    const SHAPES: [MapShape; 11] = [
        MapShape::Circle,
        MapShape::Circle,
        MapShape::Circle,
        MapShape::Triangle,
        MapShape::Triangle,
        MapShape::Square,
        MapShape::Square,
        MapShape::Diamond,
        MapShape::Pentagon,
        MapShape::Star,
        MapShape::Cross,
    ];
    let mut st: Vec<MapStation> = Vec::new();
    let want = 15 + (rng.next_f32() * 5.0).floor() as usize;
    let mut guard = 0;
    while st.len() < want && guard < 2000 {
        guard += 1;
        let gx = 1 + (rng.next_f32() * (nx - 2) as f32).floor() as i32;
        let gy = (rng.next_f32() * ny as f32).floor() as i32;
        if st
            .iter()
            .any(|s| (s.gx - gx).abs().max((s.gy - gy).abs()) < 2)
        {
            continue;
        }
        let shape = SHAPES[(rng.next_f32() * SHAPES.len() as f32).floor() as usize % SHAPES.len()];
        st.push(MapStation {
            gx,
            gy,
            shape,
            lines: Vec::new(),
        });
    }

    // Greedy lines
    let n_lines = 4 + usize::from(rng.next_f32() < 0.5);
    let mut order = cols.to_vec();
    for i in (1..order.len()).rev() {
        let j = (rng.next_f32() * (i + 1) as f32).floor() as usize;
        order.swap(i, j);
    }
    let mut lines: Vec<MapLine> = Vec::new();
    for &line_col in order.iter().take(n_lines) {
        let mut pool: Vec<usize> = (0..st.len()).filter(|&i| st[i].lines.is_empty()).collect();
        if pool.is_empty() {
            pool = (0..st.len()).collect();
        }
        let mut scored: Vec<(f32, usize)> = pool
            .into_iter()
            .map(|idx| {
                let s = &st[idx];
                let edge_d = s.gx.min(nx - 1 - s.gx).min(s.gy).min(ny - 1 - s.gy) as f32;
                (edge_d + (rng.next_f32() - 0.5) * 3.0, idx)
            })
            .collect();
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cur = scored[0].1;
        let mut path = vec![cur];
        let mut hx = nx as f32 * 0.5 - st[cur].gx as f32;
        let mut hy = ny as f32 * 0.5 - st[cur].gy as f32;
        let len = 5 + (rng.next_f32() * 4.0).floor() as usize;
        for _ in 1..len {
            let mut best: Option<usize> = None;
            let mut bs = 1e9f32;
            for (si, s) in st.iter().enumerate() {
                if path.contains(&si) {
                    continue;
                }
                let dx = (s.gx - st[cur].gx) as f32;
                let dy = (s.gy - st[cur].gy) as f32;
                let d = dx.hypot(dy);
                if !(1.5..=9.0).contains(&d) {
                    continue;
                }
                let hl = hx.hypot(hy).max(1.0);
                let cos = (dx * hx + dy * hy) / (d * hl);
                if cos < 0.25 {
                    continue;
                }
                let sc = d * (1.6 - cos) + s.lines.len() as f32 * 2.2 + rng.next_f32() * 1.5;
                if sc < bs {
                    bs = sc;
                    best = Some(si);
                }
            }
            let Some(next_i) = best else { break };
            hx = hx * 0.4 + (st[next_i].gx - st[cur].gx) as f32;
            hy = hy * 0.4 + (st[next_i].gy - st[cur].gy) as f32;
            path.push(next_i);
            cur = next_i;
        }
        if path.len() < 3 {
            continue;
        }
        let line_idx = lines.len();
        for &si in &path {
            st[si].lines.push(line_idx);
        }
        lines.push(MapLine {
            col: line_col,
            path,
        });
    }

    // Shared segments for parallel miter offsets
    let mut seg: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let key_of = |a: usize, b: usize| if a < b { (a, b) } else { (b, a) };
    for (li, l) in lines.iter().enumerate() {
        for n in 0..l.path.len().saturating_sub(1) {
            seg.entry(key_of(l.path[n], l.path[n + 1]))
                .or_default()
                .push(li);
        }
    }

    let hop = |a: &MapStation, b: &MapStation, diag_first: bool| -> [(i32, i32); 3] {
        let dx = b.gx - a.gx;
        let dy = b.gy - a.gy;
        let m = dx.abs().min(dy.abs());
        let sx = dx.signum();
        let sy = dy.signum();
        let mid = if diag_first {
            (a.gx + sx * m, a.gy + sy * m)
        } else {
            (b.gx - sx * m, b.gy - sy * m)
        };
        [(a.gx, a.gy), mid, (b.gx, b.gy)]
    };

    let offset_poly = |pts: &[(f32, f32)], d: f32| -> Vec<(f32, f32)> {
        let nrm = |p: (f32, f32), q: (f32, f32)| -> (f32, f32) {
            let vx = q.0 - p.0;
            let vy = q.1 - p.1;
            let l = vx.hypot(vy).max(1.0);
            (-vy / l, vx / l)
        };
        let mut out = Vec::with_capacity(pts.len());
        for i in 0..pts.len() {
            let a = if i > 0 {
                Some(nrm(pts[i - 1], pts[i]))
            } else {
                None
            };
            let b = if i + 1 < pts.len() {
                Some(nrm(pts[i], pts[i + 1]))
            } else {
                None
            };
            let (nx_v, ny_v) = match (a, b) {
                (Some(na), Some(nb)) => (na.0 + nb.0, na.1 + nb.1),
                (Some(na), None) => na,
                (None, Some(nb)) => nb,
                (None, None) => (0.0, 1.0),
            };
            let l = nx_v.hypot(ny_v).max(1.0);
            let n = (nx_v / l, ny_v / l);
            let r_ref = a.or(b).unwrap_or((0.0, 1.0));
            let cos = n.0 * r_ref.0 + n.1 * r_ref.1;
            let s = d / cos.max(0.5);
            out.push((pts[i].0 + n.0 * s, pts[i].1 + n.1 * s));
        }
        out
    };

    let mut ends: Vec<(f32, f32, f32, f32, [u8; 4])> = Vec::new();
    for (li, l) in lines.iter().enumerate() {
        for n in 0..l.path.len().saturating_sub(1) {
            let a = l.path[n];
            let b = l.path[n + 1];
            let users = &seg[&key_of(a, b)];
            let idx = users.iter().position(|&u| u == li).unwrap_or(0);
            let cnt = users.len();
            let (ai, bi) = if a > b { (b, a) } else { (a, b) };
            let diag_first = ((ai * 7 + bi * 3) % 2) == 0;
            let mut pts: Vec<(f32, f32)> = hop(&st[ai], &st[bi], diag_first)
                .into_iter()
                .map(|(gx, gy)| to_px(gx, gy))
                .collect();
            if cnt > 1 {
                pts = offset_poly(&pts, (idx as f32 - (cnt as f32 - 1.0) * 0.5) * 5.0);
            }
            cv.stroke_polyline(&pts, 5.0, true, l.col);
        }
        // Terminus bars
        for &(si, ti) in &[
            (l.path[0], l.path[1]),
            (l.path[l.path.len() - 1], l.path[l.path.len() - 2]),
        ] {
            let (px, py) = to_px(st[si].gx, st[si].gy);
            let (qx, qy) = to_px(st[ti].gx, st[ti].gy);
            let vx = px - qx;
            let vy = py - qy;
            let ax = if vx > 0.0 {
                1.0
            } else if vx < 0.0 {
                -1.0
            } else {
                0.0
            };
            let ay = if vy > 0.0 {
                1.0
            } else if vy < 0.0 {
                -1.0
            } else {
                0.0
            };
            let is_diag = vx.abs().min(vy.abs()) > 0.5 && (vx.abs() - vy.abs()).abs() < 1.0;
            let (mut dx, mut dy): (f32, f32) = (ax, ay);
            if !is_diag {
                if vx.abs() > vy.abs() {
                    dy = 0.0;
                } else {
                    dx = 0.0;
                }
            }
            let len = dx.hypot(dy).max(1.0);
            dx /= len;
            dy /= len;
            ends.push((px, py, dx, dy, l.col));
        }
    }
    for (px, py, dx, dy, col) in ends {
        cv.stroke_segment(px, py, px + dx * 9.0, py + dy * 9.0, 5.0, false, col);
        cv.stroke_segment(
            px + dx * 9.0 - dy * 6.0,
            py + dy * 9.0 + dx * 6.0,
            px + dx * 9.0 + dy * 6.0,
            py + dy * 9.0 - dx * 6.0,
            5.0,
            false,
            col,
        );
    }

    // Quantize every pixel in the map rect to the sheet's palette
    let pal = [
        bg, river, ink, white, red_pin, cols[0], cols[1], cols[2], cols[3], cols[4], cols[5],
        cols[6],
    ];
    for py in y0..(y0 + h) {
        let row = py as usize * cv.w;
        for px in x0..(x0 + w) {
            let idx = (row + px as usize) * 4;
            let r_c = cv.buf[idx] as i32;
            let g_c = cv.buf[idx + 1] as i32;
            let b_c = cv.buf[idx + 2] as i32;
            let mut bi = 0usize;
            let mut bd = i32::MAX;
            for (p_i, pc) in pal.iter().enumerate() {
                let dr = r_c - pc[0] as i32;
                let dg = g_c - pc[1] as i32;
                let db = b_c - pc[2] as i32;
                let d = dr * dr + dg * dg + db * db;
                if d < bd {
                    bd = d;
                    bi = p_i;
                }
            }
            cv.buf[idx..idx + 4].copy_from_slice(&pal[bi]);
        }
    }

    // Crisp station shapes drawn on top
    let draw_station = |cv: &mut Canvas<'_>, s: &MapStation| {
        let (fpx, fpy) = to_px(s.gx, s.gy);
        let px = fpx.round();
        let py = fpy.round();
        let r = 4.0f32;
        if s.lines.len() > 1 {
            cv.fill_circle(px, py, 7.0, ink);
            cv.fill_circle(px, py, 5.0, white);
        }
        let draw_shape = |cv: &mut Canvas<'_>, grow: f32, col: [u8; 4]| {
            let r2 = r + grow;
            match s.shape {
                MapShape::Circle => cv.fill_circle(px, py, r2, col),
                MapShape::Triangle => {
                    let pts = regular_poly(px, py, 3, r2 + 1.0, -PI * 0.5, None);
                    cv.fill_poly(&pts, col);
                }
                MapShape::Square => {
                    cv.rect(
                        (px - r2 + 0.5).round() as i32,
                        (py - r2 + 0.5).round() as i32,
                        (r2 * 2.0 - 1.0).round() as i32,
                        (r2 * 2.0 - 1.0).round() as i32,
                        col,
                    );
                }
                MapShape::Diamond => {
                    let pts = regular_poly(px, py, 4, r2 + 0.5, 0.0, None);
                    cv.fill_poly(&pts, col);
                }
                MapShape::Pentagon => {
                    let pts = regular_poly(px, py, 5, r2 + 0.5, -PI * 0.5, None);
                    cv.fill_poly(&pts, col);
                }
                MapShape::Star => {
                    let pts = regular_poly(px, py, 5, r2 + 1.5, -PI * 0.5, Some(0.5));
                    cv.fill_poly(&pts, col);
                }
                MapShape::Cross => {
                    cv.rect(
                        (px - r2).round() as i32,
                        (py - 1.5 - grow * 0.5).round() as i32,
                        (r2 * 2.0).round() as i32,
                        (3.0 + grow).round() as i32,
                        col,
                    );
                    cv.rect(
                        (px - 1.5 - grow * 0.5).round() as i32,
                        (py - r2).round() as i32,
                        (3.0 + grow).round() as i32,
                        (r2 * 2.0).round() as i32,
                        col,
                    );
                }
            }
        };
        draw_shape(cv, 1.5, ink);
        draw_shape(cv, 0.0, white);
    };

    for s in &st {
        if !s.lines.is_empty() {
            draw_station(cv, s);
        }
    }
    for s in st.iter().filter(|s| s.lines.is_empty()).take(2) {
        draw_station(cv, s);
    }

    // "You are here" marker
    let used: Vec<usize> = (0..st.len()).filter(|&i| !st[i].lines.is_empty()).collect();
    let here_idx = if !used.is_empty() {
        Some(used[(rng.next_f32() * used.len() as f32).floor() as usize % used.len()])
    } else if !st.is_empty() {
        Some(0)
    } else {
        None
    };
    if let Some(hi) = here_idx {
        let (fpx, fpy) = to_px(st[hi].gx, st[hi].gy);
        let px = fpx.round() as i32;
        let py = fpy.round() as i32;
        cv.stroke_circle(px as f32, py as f32, 9.0, 2.0, red_pin);
        let right = px < x0 + w - 70;
        let tx = if right { px + 13 } else { px - 13 };
        let mut lbl = [0u32; 8];
        lbl[0] = 0x73FE;
        lbl[1] = 0x5728;
        lbl[2] = 0x5730;
        lbl[3] = 0x0020;
        let st_jp = STATIONS_JP[k];
        lbl[4..4 + st_jp.len()].copy_from_slice(st_jp);
        let lbl_slice = &lbl[..4 + st_jp.len()];
        let (ink_w, _) = measure_ink_size(lbl_slice, 1, 70);
        let tw = (ink_w + 6).min(76);
        let bx = if right { tx - 3 } else { tx - tw + 3 };
        cv.rect(bx, py - 7, tw, 14, white);
        cv.text_cps_centered(
            lbl_slice,
            tx,
            py,
            1,
            red_pin,
            if right {
                TextAlign::Left
            } else {
                TextAlign::Right
            },
            70,
        );
    }

    cv.reset_clip();

    // Header bar and border
    cv.rect(x0, y0, w, 14, ink);
    let hdr = [
        0x8DEFu32,
        0x7DDA,
        0x56F3,
        0x0020,
        0x0020,
        b'R' as u32,
        b'o' as u32,
        b'u' as u32,
        b't' as u32,
        b'e' as u32,
        b' ' as u32,
        b'M' as u32,
        b'a' as u32,
        b'p' as u32,
    ];
    cv.text_cps_centered(&hdr, x0 + 6, y0 + 7, 1, bg, TextAlign::Left, 160);
    for (i, l) in lines.iter().enumerate() {
        cv.rect(x0 + w - 10 - i as i32 * 10, y0 + 4, 8, 6, l.col);
    }
    cv.frame(x0, y0, w, h, ink, 1);
}

fn regular_poly(
    cx: f32,
    cy: f32,
    n: usize,
    rad: f32,
    rot: f32,
    inner: Option<f32>,
) -> Vec<(f32, f32)> {
    let count = if inner.is_some() { n * 2 } else { n };
    let mut pts = Vec::with_capacity(count);
    for i in 0..count {
        let a = rot + i as f32 * TAU / count as f32;
        let rr = match inner {
            Some(in_f) if i % 2 == 1 => rad * in_f,
            _ => rad,
        };
        pts.push((cx + a.cos() * rr, cy + a.sin() * rr));
    }
    pts
}

// -----------------------------------------------------------------------------
//  Station things: bins, ticket machine, info desk/sign, gate, train, wet, shops, shutter, signal
// -----------------------------------------------------------------------------

fn build_station_things(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    // Litter bins
    const BINS: [([u8; 4], &[u32], &str); 3] = [
        (
            rgb(0xc8, 0x30, 0x2c),
            &[0x3082, 0x3048, 0x308B, 0x3054, 0x307F],
            "Burnable",
        ),
        (
            rgb(0x2d, 0x5f, 0xa8),
            &[0x3073, 0x3093, 0x30FB, 0x304B, 0x3093],
            "Cans",
        ),
        (
            rgb(0x3c, 0x9e, 0x57),
            &[0x30DA, 0x30C3, 0x30C8, 0x30DC, 0x30C8, 0x30EB],
            "PET",
        ),
    ];
    for (k, &(col, jp, en)) in BINS.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, BIN_NAMES[k], 40, 84);
        cv.rect(x, y, w, h, rgb(0xb9, 0xbf, 0xc3));
        cv.rect(x, y, w, 16, col);
        cv.rect(x + 6, y + 5, w - 12, 6, rgb(0x15, 0x15, 0x15));
        if k == 0 {
            cv.rect(x + 10, y + 5, w - 20, 6, rgb(0x15, 0x15, 0x15));
        } else {
            cv.fill_circle(
                (x + w / 2) as f32,
                (y + 8) as f32,
                4.0,
                rgb(0x15, 0x15, 0x15),
            );
        }
        cv.rect(x + 4, y + 22, w - 8, 30, rgb(0xf4, 0xf4, 0xf0));
        cv.frame(x + 4, y + 22, w - 8, 30, col, 2);
        let mut en_buf = [0u32; 64];
        let en_len = ascii_to_cps(en, &mut en_buf);
        cv.text_stack_fonts(
            y + 24,
            y + 50,
            x + w / 2,
            TextAlign::Center,
            w - 12,
            PixelFont::Fusion8,
            jp,
            1,
            rgb(0x15, 0x15, 0x15),
            PixelFont::Fusion8,
            &en_buf[..en_len],
            1,
            col,
            2,
        );
        cv.rect(x, y + h - 8, w, 8, rgb(0x6a, 0x71, 0x76));
        cv.frame(x, y, w, h, rgb(0x4b, 0x51, 0x55), 1);
    }

    // Ticket machine
    {
        let [x, y, w, h] = packer.alloc(rects, "ticket", 64, 128);
        cv.rect(x, y, w, h, rgb(0xd9, 0xdc, 0xd6));
        cv.frame(x, y, w, h, rgb(0x5e, 0x62, 0x66), 2);
        cv.rect(x + 4, y + 4, w - 8, 12, rgb(0x2f, 0x4f, 0x8f));
        let jp = [0x304Du32, 0x3063, 0x3077];
        cv.text_cps_centered(
            &jp,
            x + w / 2,
            y + 10,
            1,
            rgb(0xff, 0xff, 0xff),
            TextAlign::Center,
            w - 12,
        );
        cv.rect(x + 6, y + 22, w - 12, 34, rgb(0x0e, 0x1c, 0x33));
        cv.rect(x + 8, y + 24, w - 16, 30, rgb(0x3b, 0x8f, 0xd9));
        for r in 0..3 {
            for c in 0..3 {
                let col = if (r + c) % 2 != 0 {
                    rgb(0xe8, 0xf4, 0xff)
                } else {
                    rgb(0xbf, 0xe0, 0xff)
                };
                cv.rect(x + 11 + c * 15, y + 27 + r * 9, 12, 6, col);
            }
        }
        cv.rect(x + 8, y + 62, 18, 6, rgb(0x1d, 0x1d, 0x1d));
        cv.rect(x + 30, y + 62, 26, 6, rgb(0x1d, 0x1d, 0x1d));
        cv.rect(x + 8, y + 74, w - 16, 10, rgb(0x2b, 0x2d, 0x31));
        cv.rect(x + 12, y + 77, w - 24, 4, rgb(0x56, 0xd3, 0x8a));
        cv.rect(x + 6, y + 96, w - 12, 14, rgb(0x2b, 0x2d, 0x31));
        cv.rect(x + 10, y + 100, w - 20, 6, rgb(0x0b, 0x0b, 0x0b));
        cv.text_ascii_fusion8(
            "IC",
            x + w - 12,
            y + 90,
            2,
            rgb(0x2f, 0x4f, 0x8f),
            TextAlign::Center,
            20,
        );
    }

    // Information desk front
    {
        let [x, y, w, h] = packer.alloc(rects, "info", 192, 48);
        let blue = rgb(0x2f, 0x4f, 0x8f);
        cv.rect(x, y, w, h, blue);
        cv.rect(x, y + h - 8, w, 8, rgb(0x1d, 0x32, 0x60));
        cv.fill_circle(
            (x + 24) as f32,
            (y + 20) as f32,
            13.0,
            rgb(0xff, 0xff, 0xff),
        );
        cv.text_ascii_centered("i", x + 24, y + 20, 2, blue, TextAlign::Center, 0);
        let jp = [0x3054u32, 0x6848, 0x5185];
        let mut en_buf = [0u32; 64];
        let en_len = ascii_to_cps("Information", &mut en_buf);
        cv.text_stack_fonts(
            y,
            y + h - 8,
            x + 46,
            TextAlign::Left,
            140,
            PixelFont::Mplus10,
            &jp,
            2,
            rgb(0xff, 0xff, 0xff),
            PixelFont::Fusion8,
            &en_buf[..en_len],
            2,
            rgb(0xcf, 0xe0, 0xff),
            2,
        );
    }

    // Information hanging sign
    {
        let [x, y, w, h] = packer.alloc(rects, "infosign", 128, 32);
        let blue = rgb(0x2f, 0x4f, 0x8f);
        cv.rect(x, y, w, h, rgb(0xf4, 0xf4, 0xf0));
        cv.frame(x, y, w, h, blue, 2);
        cv.fill_circle((x + 16) as f32, (y + 16) as f32, 10.0, blue);
        cv.text_ascii_centered(
            "i",
            x + 16,
            y + 16,
            2,
            rgb(0xff, 0xff, 0xff),
            TextAlign::Center,
            0,
        );
        let jp = [0x6848u32, 0x5185, 0x6240];
        cv.text_cps_centered(
            &jp,
            x + 32,
            y + h / 2,
            2,
            rgb(0x1c, 0x27, 0x40),
            TextAlign::Left,
            60,
        );
        cv.text_ascii_fusion8("Info", x + 94, y + h / 2, 2, blue, TextAlign::Left, 32);
    }

    // Ticket gate cabinet top
    {
        let [x, y, w, h] = packer.alloc(rects, "gate", 24, 112);
        cv.rect(x, y, w, h, rgb(0xe9, 0xeb, 0xe8));
        cv.frame(x, y, w, h, rgb(0x7d, 0x83, 0x88), 1);
        cv.rect(x + 4, y + 8, w - 8, 14, rgb(0x2f, 0x6f, 0xd1));
        cv.rect(x + 7, y + 11, w - 14, 8, rgb(0x9c, 0xc8, 0xff));
        cv.rect(x + 6, y + 30, w - 12, 10, rgb(0x1d, 0x1d, 0x1d));
        cv.rect(x + 8, y + 32, w - 16, 6, rgb(0x3f, 0xe0, 0x7a));
        cv.rect(x + 5, y + h - 22, w - 10, 12, rgb(0x1d, 0x1d, 0x1d));
    }

    // Train side panel (4 m car side)
    {
        let [x, y, w, h] = packer.alloc(rects, "train", 128, 96);
        cv.rect(x, y, w, h, rgb(0x2e, 0x32, 0x38));
        cv.rect(x, y + 4, w, 3, rgb(0x43, 0x48, 0x4f));
        let draw_win = |cv: &mut Canvas<'_>, wx: i32, wy: i32, ww: i32, wh: i32| {
            cv.rect(wx - 1, wy - 1, ww + 2, wh + 2, rgb(0x15, 0x17, 0x1a));
            for r in 0..wh {
                let f = r as f32 / wh as f32;
                let c = if f < 0.5 {
                    rgb(0xff, 0x3b, 0x26)
                } else if f < 0.8 {
                    rgb(0xe1, 0x26, 0x1a)
                } else {
                    rgb(0xa8, 0x15, 0x0e)
                };
                cv.rect(wx, wy + r, ww, 1, c);
            }
            let mut s = 3;
            while s < ww - 2 {
                cv.rect(wx + s, wy, 1, 5, rgb(0x7a, 0x0c, 0x07));
                cv.rect(wx + s - 1, wy + 5, 3, 2, rgb(0x7a, 0x0c, 0x07));
                s += 6;
            }
            cv.rect(wx, wy + wh - 5, ww, 5, rgb(0x6d, 0x0b, 0x06));
        };
        draw_win(cv, x + 4, y + 29, 34, 28);
        draw_win(cv, x + 90, y + 29, 34, 28);
        cv.rect(x + 43, y + 23, 42, 65, rgb(0x15, 0x17, 0x1a));
        cv.rect(x + 44, y + 24, 19, 63, rgb(0x27, 0x2b, 0x31));
        cv.rect(x + 65, y + 24, 19, 63, rgb(0x27, 0x2b, 0x31));
        draw_win(cv, x + 48, y + 30, 11, 24);
        draw_win(cv, x + 69, y + 30, 11, 24);
        cv.rect(x + 63, y + 24, 2, 63, rgb(0x0e, 0x0f, 0x11));
        cv.rect(x + 44, y + 86, 40, 2, rgb(0x6b, 0x70, 0x78));
        cv.rect(x, y + 62, 43, 4, rgb(0x8a, 0x1f, 0x1a));
        cv.rect(x + 85, y + 62, 43, 4, rgb(0x8a, 0x1f, 0x1a));
        cv.rect(x, y + 67, 43, 1, rgb(0x43, 0x48, 0x4f));
        cv.rect(x + 85, y + 67, 43, 1, rgb(0x43, 0x48, 0x4f));
        cv.rect(x, y + 88, w, 8, rgb(0x1b, 0x1d, 0x20));
    }

    // Caution A-frame board
    {
        let [x, y, w, h] = packer.alloc(rects, "wet", 40, 64);
        let yel = rgb(0xf2, 0xc2, 0x00);
        let ink = rgb(0x14, 0x14, 0x14);
        cv.rect(x, y, w, h, yel);
        cv.frame(x, y, w, h, rgb(0x8a, 0x6d, 0x00), 1);
        cv.fill_poly(
            &[
                ((x + 20) as f32, (y + 6) as f32),
                ((x + 34) as f32, (y + 30) as f32),
                ((x + 6) as f32, (y + 30) as f32),
            ],
            ink,
        );
        cv.fill_poly(
            &[
                ((x + 20) as f32, (y + 11) as f32),
                ((x + 30) as f32, (y + 28) as f32),
                ((x + 10) as f32, (y + 28) as f32),
            ],
            yel,
        );
        cv.rect(x + 19, y + 15, 3, 8, ink);
        cv.rect(x + 19, y + 25, 3, 2, ink);
        let jp = [0x8DB3u32, 0x5143, 0x6CE8, 0x610F];
        let mut en_buf = [0u32; 64];
        let en_len = ascii_to_cps("CAUTION", &mut en_buf);
        cv.text_stack_fonts(
            y + 31,
            y + h - 1,
            x + w / 2,
            TextAlign::Center,
            w - 4,
            PixelFont::Fusion8,
            &jp,
            1,
            ink,
            PixelFont::Fusion8,
            &en_buf[..en_len],
            1,
            ink,
            3,
        );
    }

    // Shop fronts
    type ShopSpec<'a> = (&'a [u32], &'a str, [u8; 4], [u8; 4]);
    const SHOPS: [ShopSpec<'static>; 3] = [
        (
            &[0x55AB, 0x8336, 0x0020, 0x307E, 0x3069, 0x308D, 0x307F],
            "COFFEE",
            rgb(0x6b, 0x3f, 0x22),
            rgb(0xf5, 0xe6, 0xc8),
        ),
        (
            &[0x66F8, 0x5E97, 0x0020, 0x3072, 0x304B, 0x308A, 0x5802],
            "BOOKS",
            rgb(0x1f, 0x4a, 0x3a),
            rgb(0xe8, 0xf3, 0xec),
        ),
        (
            &[0x58F2, 0x5E97],
            "KIOSK",
            rgb(0xc8, 0x30, 0x2c),
            rgb(0xff, 0xff, 0xff),
        ),
    ];
    for (k, &(jp, en, bg, fg)) in SHOPS.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, SHOP_NAMES[k], 160, 32);
        cv.rect(x, y, w, h, bg);
        cv.frame(x, y, w, h, rgb(0x15, 0x15, 0x15), 2);
        cv.text_cps_centered(jp, x + 10, y + h / 2, 2, fg, TextAlign::Left, 80);
        cv.text_ascii_fusion8(en, x + w - 10, y + h / 2, 2, fg, TextAlign::Right, 62);
    }

    // Shutter
    {
        let [x, y, w, h] = packer.alloc(rects, "shutter", 32, 32);
        cv.rect(x, y, w, h, rgb(0x9d, 0xa3, 0xa8));
        for i in 0..8 {
            cv.rect(x, y + i * 4, w, 1, rgb(0xc4, 0xc9, 0xcc));
            cv.rect(x, y + i * 4 + 3, w, 1, rgb(0x6d, 0x72, 0x76));
        }
    }

    // Track signal
    {
        let [x, y, w, h] = packer.alloc(rects, "signal", 16, 32);
        cv.rect(x, y, w, h, rgb(0x12, 0x12, 0x12));
        cv.fill_circle((x + 8) as f32, (y + 9) as f32, 5.0, rgb(0xff, 0x2a, 0x1a));
        cv.fill_circle((x + 8) as f32, (y + 23) as f32, 5.0, rgb(0x3a, 0x12, 0x10));
    }
}

// -----------------------------------------------------------------------------
//  Plants, roots, mushrooms, clock, blank ad, captions
// -----------------------------------------------------------------------------

fn build_plant_sprites(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    let mut rng = Mulberry32::new(0x02f6_e2b1);
    const GR: [[u8; 4]; 5] = [
        rgb(0x2f, 0x5a, 0x1e),
        rgb(0x3f, 0x74, 0x26),
        rgb(0x56, 0x90, 0x2f),
        rgb(0x6f, 0xa8, 0x3a),
        rgb(0x86, 0xbb, 0x45),
    ];

    let blade = |cv: &mut Canvas<'_>,
                 rng: &mut Mulberry32,
                 x0: f32,
                 y0: f32,
                 h: f32,
                 lean: f32,
                 cols: &[[u8; 4]]|
     -> (f32, f32) {
        let mut x = x0;
        let steps = h.ceil() as i32;
        for i in 0..steps {
            let fi = i as f32;
            if fi >= h {
                break;
            }
            let ci = ((fi / h * cols.len() as f32).floor() as usize).min(cols.len() - 1);
            cv.px(x as i32, (y0 - fi) as i32, cols[ci]);
            if fi > h * 0.35 && rng.next_f32() < lean.abs() {
                x += if lean > 0.0 {
                    1.0
                } else if lean < 0.0 {
                    -1.0
                } else {
                    0.0
                };
            }
        }
        (x, y0 - h)
    };

    // Grass tufts
    const DRY_GR: [[u8; 4]; 3] = [
        rgb(0x4d, 0x6b, 0x2a),
        rgb(0x7d, 0x8f, 0x3a),
        rgb(0xa3, 0x9a, 0x52),
    ];
    for (k, &name) in GRASS_NAMES.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, name, 14, 14);
        cv.clear_rect(x, y, w, h);
        cv.set_clip(x, y, w, h);
        let n = 9 + k * 3;
        for _ in 0..n {
            let bx = x as f32 + 2.0 + rng.next_f32() * (w - 4) as f32;
            let bh = 4.0
                + rng.next_f32()
                    * (h - 5) as f32
                    * (1.0 - (bx - x as f32 - w as f32 * 0.5).abs() / w as f32);
            let lean =
                (bx - x as f32 - w as f32 * 0.5) / w as f32 * 1.2 + (rng.next_f32() - 0.5) * 0.4;
            blade(cv, &mut rng, bx, (y + h - 1) as f32, bh, lean, &GR);
        }
        if k == 2 {
            for _ in 0..4 {
                let bx = x as f32 + 3.0 + rng.next_f32() * (w - 6) as f32;
                let bh = 9.0 + rng.next_f32() * 3.0;
                let lean = (rng.next_f32() - 0.5) * 0.3;
                blade(cv, &mut rng, bx, (y + h - 1) as f32, bh, lean, &DRY_GR);
            }
        }
        cv.reset_clip();
    }

    // Flowers
    const PET: [[[u8; 4]; 3]; 3] = [
        [
            rgb(0xf2, 0xef, 0xe4),
            rgb(0xd9, 0xd4, 0xc2),
            rgb(0xf4, 0xc4, 0x30),
        ],
        [
            rgb(0xf4, 0xc4, 0x30),
            rgb(0xd8, 0x9b, 0x1c),
            rgb(0x7a, 0x4a, 0x12),
        ],
        [
            rgb(0xc5, 0x6a, 0xa8),
            rgb(0x9b, 0x46, 0x85),
            rgb(0xf1, 0xd3, 0x6b),
        ],
    ];
    const STEM: [[u8; 4]; 2] = [rgb(0x3f, 0x74, 0x26), rgb(0x4f, 0x85, 0x2c)];
    for k in 0..3usize {
        let [x, y, w, h] = packer.alloc(rects, FLOWER_NAMES[k], 14, 16);
        cv.clear_rect(x, y, w, h);
        cv.set_clip(x, y, w, h);
        for _ in 0..6 {
            let bx = x as f32 + 2.0 + rng.next_f32() * (w - 4) as f32;
            let bh = 3.0 + rng.next_f32() * 4.0;
            let lean = (rng.next_f32() - 0.5) * 0.6;
            blade(cv, &mut rng, bx, (y + h - 1) as f32, bh, lean, &GR);
        }
        let heads = 2 + if k == 2 { 2 } else { 1 };
        for _ in 0..heads {
            let bx = x as f32 + 3.0 + rng.next_f32() * (w - 6) as f32;
            let bh = 7.0 + rng.next_f32() * (h - 10) as f32;
            let lean = (rng.next_f32() - 0.5) * 0.5;
            let (cx, cy) = blade(cv, &mut rng, bx, (y + h - 1) as f32, bh, lean, &STEM);
            let [p0, p1, mid] = PET[k];
            for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                cv.px((cx + dx) as i32, (cy + dy) as i32, p0);
            }
            if k != 2 {
                cv.px((cx - 1.0) as i32, (cy - 1.0) as i32, p1);
                cv.px((cx + 1.0) as i32, (cy + 1.0) as i32, p1);
            } else {
                cv.px(cx as i32, (cy - 2.0) as i32, p0);
                cv.px((cx - 1.0) as i32, (cy - 1.0) as i32, p1);
                cv.px((cx + 1.0) as i32, (cy - 1.0) as i32, p1);
            }
            cv.px(cx as i32, cy as i32, mid);
        }
        cv.reset_clip();
    }

    // Small trees
    const LV_0: [[u8; 4]; 5] = [
        rgb(0x20, 0x3f, 0x1c),
        rgb(0x2c, 0x5a, 0x22),
        rgb(0x3e, 0x73, 0x30),
        rgb(0x54, 0x8c, 0x3a),
        rgb(0x72, 0xa6, 0x4b),
    ];
    const LV_1: [[u8; 4]; 5] = [
        rgb(0x24, 0x46, 0x1a),
        rgb(0x31, 0x60, 0x1f),
        rgb(0x45, 0x7a, 0x29),
        rgb(0x5f, 0x96, 0x34),
        rgb(0x7c, 0xae, 0x43),
    ];

    #[allow(clippy::too_many_arguments)]
    fn tree_branch(
        cv: &mut Canvas<'_>,
        rng: &mut Mulberry32,
        tips: &mut Vec<(f32, f32)>,
        bx: f32,
        by: f32,
        len: f32,
        mut ang: f32,
        wid: i32,
        depth: i32,
    ) {
        let mut cx = bx;
        let mut cy = by;
        let steps = len.ceil() as i32;
        for i in 0..steps {
            if i as f32 >= len {
                break;
            }
            cx += ang.cos();
            cy -= ang.sin();
            ang += (rng.next_f32() - 0.5) * 0.25;
            for q in 0..wid {
                let col = if q == 0 {
                    rgb(0x3a, 0x2a, 0x1c)
                } else if q == wid - 1 {
                    rgb(0x6e, 0x52, 0x36)
                } else {
                    rgb(0x54, 0x40, 0x29)
                };
                cv.px((cx + (q - (wid >> 1)) as f32) as i32, cy as i32, col);
            }
        }
        if depth <= 0 || len < 4.0 {
            tips.push((cx, cy));
            return;
        }
        let nb = 2 + usize::from(rng.next_f32() < 0.4);
        for b in 0..nb {
            let next_len = len * (0.55 + rng.next_f32() * 0.2);
            let next_ang =
                ang + (b as f32 - (nb as f32 - 1.0) * 0.5) * (0.55 + rng.next_f32() * 0.3);
            tree_branch(
                cv,
                rng,
                tips,
                cx,
                cy,
                next_len,
                next_ang,
                (wid - 1).max(1),
                depth - 1,
            );
        }
        tips.push((cx, cy));
    }

    for (k, &name) in TREE_NAMES.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, name, 48, 64);
        cv.clear_rect(x, y, w, h);
        cv.set_clip(x, y, w, h);
        let mut tips = Vec::new();
        let init_ang = PI * 0.5 + (rng.next_f32() - 0.5) * 0.2;
        tree_branch(
            cv,
            &mut rng,
            &mut tips,
            x as f32 + w as f32 * 0.5 + if k != 0 { 3.0 } else { -2.0 },
            (y + h - 1) as f32,
            20.0 + k as f32 * 4.0,
            init_ang,
            3,
            3,
        );
        let lv = if k != 0 { &LV_1 } else { &LV_0 };
        for (tx, ty) in tips {
            let r = 4.0 + rng.next_f32() * 5.0;
            let ri = r.ceil() as i32;
            for yy in -ri..=ri {
                for xx in -ri..=ri {
                    let fxx = xx as f32;
                    let fyy = yy as f32;
                    let d = fxx.hypot(fyy * 1.15) / r;
                    if d > 1.0 || rng.next_f32() < d * 0.55 {
                        continue;
                    }
                    let sh = (((1.0 - d) * 2.2 + (-fyy / r) * 1.5 + rng.next_f32() * 1.2).floor()
                        as i32)
                        .clamp(0, 4) as usize;
                    let px_x = (tx + fxx) as i32;
                    let px_y = (ty + fyy) as i32;
                    if px_x < x || px_x >= x + w || px_y < y || px_y >= y + h - 6 {
                        continue;
                    }
                    cv.px(px_x, px_y, lv[sh]);
                }
            }
        }
        cv.reset_clip();
    }

    // Hanging vines
    for (k, &name) in VINE_NAMES.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, name, 24, 48);
        cv.clear_rect(x, y, w, h);
        cv.set_clip(x, y, w, h);
        let strands = 5 + k * 2;
        for _ in 0..strands {
            let mut cx = x as f32 + 2.0 + rng.next_f32() * (w - 4) as f32;
            let len = 12.0 + rng.next_f32() * (h - 14) as f32;
            let steps = len.ceil() as i32;
            for j in 0..steps {
                if j as f32 >= len {
                    break;
                }
                let col = if (j as f32) < len * 0.5 { GR[0] } else { GR[1] };
                cv.px(cx as i32, y + j, col);
                if rng.next_f32() < 0.15 {
                    cx += if rng.next_f32() < 0.5 { -1.0 } else { 1.0 };
                }
                cx = cx.clamp((x + 1) as f32, (x + w - 2) as f32);
                if rng.next_f32() < 0.42 {
                    let sd = if rng.next_f32() < 0.5 { -1 } else { 1 };
                    let ci = 2 + (rng.next_f32() * 3.0).floor() as usize;
                    cv.px(cx as i32 + sd, y + j, GR[ci.min(4)]);
                    if rng.next_f32() < 0.5 {
                        cv.px(cx as i32 + sd * 2, y + j, GR[3]);
                    }
                }
            }
        }
        for i in 0..w {
            if rng.next_f32() < 0.8 {
                let ci = (rng.next_f32() * 3.0).floor() as usize;
                cv.px(x + i, y, GR[ci.min(2)]);
            }
        }
        cv.reset_clip();
    }
}

fn build_root_sprites(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    let mut rng = Mulberry32::new(0x0051_a7e3);
    const RC: [[u8; 4]; 4] = [
        rgb(0x04, 0x02, 0x03),
        rgb(0x0b, 0x05, 0x07),
        rgb(0x15, 0x0a, 0x0d),
        rgb(0x24, 0x12, 0x1a),
    ];

    #[allow(clippy::too_many_arguments)]
    fn tendril(
        cv: &mut Canvas<'_>,
        rng: &mut Mulberry32,
        bx: f32,
        by: f32,
        len: f32,
        mut ang: f32,
        wid: i32,
        depth: i32,
        curl: f32,
    ) {
        let mut cx = bx;
        let mut cy = by;
        let steps = len.ceil() as i32;
        for i in 0..steps {
            if i as f32 >= len {
                break;
            }
            cx += ang.cos();
            cy -= ang.sin();
            ang += (rng.next_f32() - 0.5) * 0.5 + curl;
            let ww = ((wid as f32 * (1.0 - i as f32 / len * 0.6)).round() as i32).max(1);
            for q in 0..ww {
                let col = if q == ww - 1 && ww > 1 {
                    RC[3]
                } else if q == 0 {
                    RC[0]
                } else if rng.next_f32() < 0.3 {
                    RC[2]
                } else {
                    RC[1]
                };
                cv.px((cx + (q - (ww >> 1)) as f32) as i32, cy as i32, col);
            }
        }
        if depth <= 0 || len < 3.0 {
            return;
        }
        let nb = 1 + usize::from(rng.next_f32() < 0.6);
        for _ in 0..nb {
            let next_len = len * (0.5 + rng.next_f32() * 0.3);
            let sgn = if rng.next_f32() < 0.5 { -1.0 } else { 1.0 };
            let next_ang = ang + sgn * (0.5 + rng.next_f32() * 0.6);
            tendril(
                cv,
                rng,
                cx,
                cy,
                next_len,
                next_ang,
                (wid - 1).max(1),
                depth - 1,
                -curl * 0.8,
            );
        }
    }

    // Low root clumps
    for (k, &name) in ROOT_NAMES.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, name, 16, 14);
        cv.clear_rect(x, y, w, h);
        cv.set_clip(x, y, w, h);
        let n = 3 + k;
        for _ in 0..n {
            let bx = x as f32 + 2.0 + rng.next_f32() * (w - 4) as f32;
            let len = 5.0 + rng.next_f32() * 6.0;
            let ang = PI * 0.5 + (rng.next_f32() - 0.5) * 1.4;
            let curl = (rng.next_f32() - 0.5) * 0.12;
            tendril(cv, &mut rng, bx, (y + h - 1) as f32, len, ang, 3, 2, curl);
        }
        for xx in x..(x + w) {
            if rng.next_f32() < 0.7 {
                cv.px(xx, y + h - 1, RC[1]);
            }
        }
        cv.reset_clip();
    }

    // Tall twisting root mass
    for &name in &ROOTTREE_NAMES {
        let [x, y, w, h] = packer.alloc(rects, name, 48, 64);
        cv.clear_rect(x, y, w, h);
        cv.set_clip(x, y, w, h);
        for i in 0..4 {
            let fi = i as f32 - 1.5;
            let len = 26.0 + rng.next_f32() * 14.0;
            tendril(
                cv,
                &mut rng,
                x as f32 + w as f32 * 0.5 + fi * 4.0,
                (y + h - 1) as f32,
                len,
                PI * 0.5 + fi * 0.18,
                5 - (i & 1),
                4,
                fi * 0.03,
            );
        }
        for _ in 0..6 {
            let bx = x as f32 + w as f32 * 0.5 + (rng.next_f32() - 0.5) * 10.0;
            let len = 8.0 + rng.next_f32() * 8.0;
            let ang = PI * (0.1 + rng.next_f32() * 0.8);
            tendril(cv, &mut rng, bx, (y + h - 1) as f32, len, ang, 3, 1, 0.0);
        }
        cv.reset_clip();
    }

    // Hanging ceiling veins
    for (k, &name) in VEIN_NAMES.iter().enumerate() {
        let [x, y, w, h] = packer.alloc(rects, name, 24, 48);
        cv.clear_rect(x, y, w, h);
        cv.set_clip(x, y, w, h);
        for xx in x..(x + w) {
            cv.px(xx, y, RC[1]);
            if rng.next_f32() < 0.6 {
                cv.px(xx, y + 1, RC[0]);
            }
        }
        let n = 4 + k * 2;
        for _ in 0..n {
            let bx = x as f32 + 2.0 + rng.next_f32() * (w - 4) as f32;
            let len = 14.0 + rng.next_f32() * 26.0;
            let ang = -PI * 0.5 + (rng.next_f32() - 0.5) * 0.5;
            let curl = (rng.next_f32() - 0.5) * 0.06;
            tendril(cv, &mut rng, bx, (y + 1) as f32, len, ang, 3, 2, curl);
        }
        cv.reset_clip();
    }
}

fn build_shroom_sprites(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    let mut rng = Mulberry32::new(0x007f_4a11);
    const CAPS: [[[u8; 4]; 3]; 3] = [
        [
            rgb(0x2f, 0xd8, 0xc8),
            rgb(0x7f, 0xf5, 0xe6),
            rgb(0x16, 0x8f, 0x86),
        ],
        [
            rgb(0x7c, 0xf0, 0x5a),
            rgb(0xc4, 0xff, 0x9a),
            rgb(0x3f, 0x9a, 0x2c),
        ],
        [
            rgb(0x5a, 0xa8, 0xff),
            rgb(0xa9, 0xd4, 0xff),
            rgb(0x2c, 0x5f, 0xb0),
        ],
    ];

    for k in 0..3usize {
        let [x, y, w, h] = packer.alloc(rects, SHROOM_NAMES[k], 16, 14);
        cv.clear_rect(x, y, w, h);
        cv.set_clip(x, y, w, h);
        let n = 2 + k;
        let [c0, c1, c2] = CAPS[k];
        for _ in 0..n {
            let bx = x as f32 + 3.0 + rng.next_f32() * (w - 6) as f32;
            let sh = 3.0 + rng.next_f32() * 6.0;
            let cr = 1.5 + rng.next_f32() * 2.2;
            let top = (y + h - 1) as f32 - sh;
            let sh_i = sh.ceil() as i32;
            for yy in 0..sh_i {
                if yy as f32 >= sh {
                    break;
                }
                cv.px(bx as i32, y + h - 1 - yy, rgb(0x4a, 0x44, 0x3c));
                if cr > 2.5 {
                    cv.px(bx as i32 + 1, y + h - 1 - yy, rgb(0x5c, 0x55, 0x4a));
                }
            }
            let ry_max = (cr * 0.7).ceil() as i32;
            let rx_max = cr.ceil() as i32;
            for yy in -ry_max..=0 {
                for xx in -rx_max..=rx_max {
                    let d = (xx as f32 / cr).hypot(yy as f32 / (cr * 0.7));
                    if d > 1.05 {
                        continue;
                    }
                    let col = if yy == 0 {
                        c2
                    } else if d < 0.5 && yy < -1 {
                        c1
                    } else {
                        c0
                    };
                    cv.px((bx + xx as f32) as i32, (top + yy as f32) as i32, col);
                }
            }
            if cr > 2.0 {
                cv.px((bx - 1.0) as i32, (top - 1.0) as i32, rgb(0xe8, 0xff, 0xf8));
            }
        }
        cv.reset_clip();
    }
}

fn build_clock_sprite(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    let [x, y, w, h] = packer.alloc(rects, "clock", 32, 32);
    cv.clear_rect(x, y, w, h);
    let cx = x as f32 + 15.5;
    let cy = y as f32 + 15.5;
    for yy in 0..h {
        for xx in 0..w {
            let d = ((x + xx) as f32 + 0.5 - cx).hypot((y + yy) as f32 + 0.5 - cy);
            if d > 15.5 {
                continue;
            }
            let col = if d > 14.0 {
                rgb(0x4a, 0x42, 0x38)
            } else if d > 13.0 {
                rgb(0x8c, 0x81, 0x70)
            } else if (xx * 7 + yy * 13) % 11 == 0 {
                rgb(0xdd, 0xd3, 0xbd)
            } else {
                rgb(0xe8, 0xdf, 0xca)
            };
            cv.px(x + xx, y + yy, col);
        }
    }
    let tick_col = rgb(0x5b, 0x52, 0x48);
    for k in 0..12 {
        let a = k as f32 / 12.0 * TAU;
        let r0 = if k % 3 == 0 { 9.5f32 } else { 11.0f32 };
        let r1 = 12.2f32;
        let mut r = r0;
        while r <= r1 {
            cv.px(
                (cx + a.sin() * r).floor() as i32,
                (cy - a.cos() * r).floor() as i32,
                tick_col,
            );
            r += 0.5;
        }
    }
    let draw_hand = |cv: &mut Canvas<'_>, a: f32, len: f32, col: [u8; 4], wd: i32| {
        let mut r = 0.0f32;
        while r <= len {
            let px = (cx + a.sin() * r).floor() as i32;
            let py = (cy - a.cos() * r).floor() as i32;
            cv.rect(px, py, wd, wd, col);
            r += 0.5;
        }
    };
    draw_hand(
        cv,
        (4.0 + 10.0 / 60.0) / 12.0 * TAU,
        6.5,
        rgb(0x2e, 0x2a, 0x26),
        2,
    );
    draw_hand(cv, 10.0 / 60.0 * TAU, 10.0, rgb(0x2e, 0x2a, 0x26), 1);
    draw_hand(cv, 37.0 / 60.0 * TAU, 10.5, rgb(0x9c, 0x4a, 0x3a), 1);
    cv.rect(
        cx.floor() as i32 - 1,
        cy.floor() as i32 - 1,
        2,
        2,
        rgb(0x2e, 0x2a, 0x26),
    );
}

fn build_ads_and_captions(
    cv: &mut Canvas<'_>,
    packer: &mut Packer,
    rects: &mut HashMap<&'static str, [u32; 4]>,
) {
    // Blank advertising slot
    {
        let [x, y, w, h] = packer.alloc(rects, "adblank", 128, 128);
        cv.rect(x, y, w, h, rgb(0xe8, 0xe6, 0xdf));
        for i in 0..8 {
            cv.rect(x, y + i * 16, w, 1, rgb(0xd7, 0xd4, 0xcb));
        }
        let jp = [0x5E83u32, 0x544A, 0x52DF, 0x96C6, 0x4E2D];
        let mut en1 = [0u32; 64];
        let en1_len = ascii_to_cps("AD SPACE", &mut en1);
        let mut en2 = [0u32; 64];
        let en2_len = ascii_to_cps("AVAILABLE", &mut en2);
        let (_, h_jp) = measure_ink_size_in_font(PixelFont::Mplus10, &jp, 2, 112);
        let (_, h_e1) = measure_ink_size_in_font(PixelFont::Fusion8, &en1[..en1_len], 2, 112);
        let (_, h_e2) = measure_ink_size_in_font(PixelFont::Fusion8, &en2[..en2_len], 2, 112);
        let total_h = h_jp + 8 + h_e1 + 4 + h_e2;
        let top_y = (y + 7) + ((y + h - 7) - (y + 7) - total_h) / 2;
        draw_text_in_font(
            cv.buf,
            cv.w,
            cv.h,
            cv.clip,
            PixelFont::Mplus10,
            &jp,
            x + w / 2,
            top_y,
            2,
            rgb(0x5a, 0x5a, 0x5a),
            TextAlign::Center,
            TextBaseline::Top,
            112,
        );
        draw_text_in_font(
            cv.buf,
            cv.w,
            cv.h,
            cv.clip,
            PixelFont::Fusion8,
            &en1[..en1_len],
            x + w / 2,
            top_y + h_jp + 8,
            2,
            rgb(0x7a, 0x7a, 0x7a),
            TextAlign::Center,
            TextBaseline::Top,
            112,
        );
        draw_text_in_font(
            cv.buf,
            cv.w,
            cv.h,
            cv.clip,
            PixelFont::Fusion8,
            &en2[..en2_len],
            x + w / 2,
            top_y + h_jp + 8 + h_e1 + 4,
            2,
            rgb(0x7a, 0x7a, 0x7a),
            TextAlign::Center,
            TextBaseline::Top,
            112,
        );
        cv.frame(x + 6, y + 6, w - 12, h - 12, rgb(0xbd, 0xb9, 0xad), 1);
    }

    // Poster captions (transparent background, white EN + JP)
    for k in 0..4usize {
        let [x, y, w, h] = packer.alloc(rects, CAP_NAMES[k], 128, 48);
        cv.clear_rect(x, y, w, h);
        let mut en_buf = [0u32; 64];
        let en_len = ascii_to_cps(CAPTIONS_EN[k], &mut en_buf);
        cv.text_stack_centered(
            y,
            y + h,
            x + 4,
            TextAlign::Left,
            120,
            &en_buf[..en_len],
            2,
            rgb(0xff, 0xff, 0xff),
            CAPTIONS_JP[k],
            2,
            rgb(0xff, 0xff, 0xff),
            4,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_contains_all_96_reference_sprites_and_valid_clock_alpha() {
        let atlas = Atlas::build();
        assert_eq!(atlas.rects.len(), 96, "expected 96 sprites in atlas");

        let expected: Vec<String> = {
            let mut v = Vec::with_capacity(96);
            for k in 0..9 {
                for ad in ["U", "L", "R"] {
                    v.push(format!("sign{k}{ad}"));
                }
            }
            v.push("platsign".into());
            for k in 0..5 {
                v.push(format!("board{k}"));
                v.push(format!("pillar{k}"));
            }
            for k in 0..3 {
                v.push(format!("vend{k}"));
            }
            v.push("bin".into());
            for k in 0..2 {
                v.push(format!("locker{k}"));
            }
            for n in ["door", "staff", "hydrant", "vent", "toilet", "exit", "up"] {
                v.push(n.into());
            }
            for k in 0..5 {
                v.push(format!("map{k}"));
            }
            v.push("adblank".into());
            for k in 0..4 {
                v.push(format!("cap{k}"));
            }
            for k in 0..3 {
                v.push(format!("bin{k}"));
            }
            for n in ["ticket", "info", "infosign", "gate", "train", "wet"] {
                v.push(n.into());
            }
            for k in 0..3 {
                v.push(format!("shop{k}"));
            }
            for n in ["shutter", "signal"] {
                v.push(n.into());
            }
            for k in 0..3 {
                v.push(format!("grass{k}"));
                v.push(format!("flower{k}"));
                v.push(format!("root{k}"));
                v.push(format!("shroom{k}"));
            }
            for k in 0..2 {
                v.push(format!("tree{k}"));
                v.push(format!("vine{k}"));
                v.push(format!("roottree{k}"));
                v.push(format!("vein{k}"));
            }
            v.push("clock".into());
            v
        };
        assert_eq!(expected.len(), 96);
        for name in &expected {
            let r = atlas
                .rect(name)
                .unwrap_or_else(|| panic!("missing sprite {name}"));
            assert!(r[0] + r[2] <= ATLAS_W as u32, "{name} overflows width");
            assert!(r[1] + r[3] <= ATLAS_H as u32, "{name} overflows height");
        }

        // Verify clock sprite has transparent corners and opaque center
        let [cx, cy, cw, ch] = atlas.rect("clock").unwrap();
        let corner_a = atlas.rgba[((cy as usize) * ATLAS_W + cx as usize) * 4 + 3];
        let mid_a = atlas.rgba[((cy + ch / 2) as usize * ATLAS_W + (cx + cw / 2) as usize) * 4 + 3];
        assert_eq!(corner_a, 0, "clock corner must be transparent");
        assert_eq!(mid_a, 255, "clock face must be opaque");

        // Verify half-texel inset in adblank_uv and cap_uv
        let [ax, ay, aw, ah] = atlas.rect("adblank").unwrap();
        assert!((atlas.adblank_uv[0] - (ax as f32 + 0.5) / ATLAS_W as f32).abs() < 1e-6);
        assert!((atlas.adblank_uv[1] - (ay as f32 + 0.5) / ATLAS_H as f32).abs() < 1e-6);
        assert!((atlas.adblank_uv[2] - (aw as f32 - 1.0) / ATLAS_W as f32).abs() < 1e-6);
        assert!((atlas.adblank_uv[3] - (ah as f32 - 1.0) / ATLAS_H as f32).abs() < 1e-6);

        // Verify navy sign colored band (x+2..x+10) is intact and untouched by text
        let [sx, sy, _sw, sh] = atlas.rect("sign0U").unwrap();
        let band_col = BAND_COLORS[0];
        for py in (sy + 2)..(sy + sh - 2) {
            for px in (sx + 2)..(sx + 10) {
                let idx = (py as usize * ATLAS_W + px as usize) * 4;
                assert_eq!(
                    &atlas.rgba[idx..idx + 4],
                    &band_col,
                    "sign0U band pixel ({px},{py}) overwritten"
                );
            }
        }
    }

    #[test]
    fn canvas_text_respects_clip_rect() {
        let mut buf = vec![0u8; 32 * 32 * 4];
        let mut cv = Canvas::new(&mut buf, 32, 32);
        cv.set_clip(8, 8, 8, 8);
        cv.text_ascii("HELLO", 0, 14, 12, [255, 255, 255, 255], TextAlign::Left, 0);
        for y in 0..32usize {
            for x in 0..32usize {
                let inside = (8..16).contains(&x) && (8..16).contains(&y);
                let a = buf[(y * 32 + x) * 4 + 3];
                if !inside {
                    assert_eq!(a, 0, "pixel ({x},{y}) leaked outside clip rect");
                }
            }
        }
    }

    #[test]
    fn sign_text_is_vertically_centered_by_actual_ink_bounds() {
        let atlas = Atlas::build();
        let ink_y_span =
            |name: &str, rx0: u32, rx1: u32, ry0: u32, ry1: u32, ink: [u8; 4]| -> (u32, u32) {
                let [sx, sy, _, _] = atlas.rect(name).unwrap();
                let mut min_y = u32::MAX;
                let mut max_y = 0u32;
                for py in ry0..ry1 {
                    for px in rx0..rx1 {
                        let idx = ((sy + py) as usize * ATLAS_W + (sx + px) as usize) * 4;
                        if atlas.rgba[idx..idx + 4] == ink {
                            min_y = min_y.min(py);
                            max_y = max_y.max(py + 1);
                        }
                    }
                }
                assert!(
                    min_y < max_y,
                    "no ink found in {name} region ({rx0}..{rx1}, {ry0}..{ry1})"
                );
                (min_y - ry0, ry1 - max_y)
            };

        // Check hanging signs (navy + yellow): text region inside y=2..38
        for (name, rx0, rx1, fg) in [
            ("sign0U", 12, 146, rgb(0xf4, 0xf4, 0xf0)),
            ("sign7R", 12, 146, rgb(0xf4, 0xf4, 0xf0)),
            ("sign1U", 48, 146, rgb(0x14, 0x14, 0x14)),
            ("sign8L", 80, 172, rgb(0x14, 0x14, 0x14)),
            ("platsign", 40, 144, rgb(0xf4, 0xf4, 0xf0)),
        ] {
            let (top_m, bot_m) = ink_y_span(name, rx0, rx1, 2, 38, fg);
            assert!(
                top_m.abs_diff(bot_m) <= 1,
                "{name} vertical margins unbalanced: top={top_m}, bottom={bot_m}"
            );
        }

        // Check yellow sign exit badge (y=7..33)
        let (top_m, bot_m) = ink_y_span("sign1U", 8, 42, 7, 33, rgb(0xf2, 0xc2, 0x00));
        assert!(
            top_m.abs_diff(bot_m) <= 1,
            "sign1U exit badge margins unbalanced: top={top_m}, bottom={bot_m}"
        );

        // Check single-line signs (pillar, staff, hydrant, infosign, shop)
        for (name, rx0, rx1, ry0, ry1, fg) in [
            ("pillar0", 0, 90, 0, 27, rgb(0x15, 0x15, 0x15)),
            ("staff", 2, 94, 2, 22, rgb(0xc8, 0x30, 0x2c)),
            ("hydrant", 6, 54, 6, 24, rgb(0xc8, 0x30, 0x2c)),
            ("infosign", 32, 94, 2, 30, rgb(0x1c, 0x27, 0x40)),
            ("shop0", 8, 152, 2, 30, rgb(0xf5, 0xe6, 0xc8)),
            ("shop2", 8, 152, 2, 30, rgb(0xff, 0xff, 0xff)),
        ] {
            let (top_m, bot_m) = ink_y_span(name, rx0, rx1, ry0, ry1, fg);
            assert!(
                top_m.abs_diff(bot_m) <= 1,
                "{name} vertical margins unbalanced: top={top_m}, bottom={bot_m}"
            );
        }

        // Check multi-line facility/poster signs (toilet, up, info, adblank, cap0)
        let (top_m, bot_m) = ink_y_span("toilet", 40, 108, 2, 34, rgb(0xf4, 0xf4, 0xf0));
        assert!(
            top_m.abs_diff(bot_m) <= 1,
            "toilet margins unbalanced: top={top_m}, bottom={bot_m}"
        );
        let (top_m, bot_m) = ink_y_span("up", 40, 138, 2, 38, rgb(0x14, 0x14, 0x14));
        assert!(
            top_m.abs_diff(bot_m) <= 1,
            "up margins unbalanced: top={top_m}, bottom={bot_m}"
        );
        let (top_m, bot_m) = ink_y_span("cap0", 0, 128, 0, 48, rgb(0xff, 0xff, 0xff));
        assert!(
            top_m.abs_diff(bot_m) <= 1,
            "cap0 margins unbalanced: top={top_m}, bottom={bot_m}"
        );
    }

    #[test]
    fn exit_and_sign_english_text_have_thick_2px_vertical_strokes() {
        let atlas = Atlas::build();

        // Helper: assert every horizontal contiguous run of `ink` in the given sub-rect
        // has width >= 2px (no 1px-thin or dropped vertical stems) and at least one run exists.
        let assert_min_run_2px = |name: &str,
                                  rx0: u32,
                                  rx1: u32,
                                  ry0: u32,
                                  ry1: u32,
                                  ink: [u8; 4]| {
            let [sx, sy, _, _] = atlas.rect(name).unwrap();
            let mut total_runs = 0usize;
            for py in ry0..ry1 {
                let mut x = rx0;
                while x < rx1 {
                    let idx = ((sy + py) as usize * ATLAS_W + (sx + x) as usize) * 4;
                    if atlas.rgba[idx..idx + 4] == ink {
                        let start = x;
                        while x < rx1 {
                            let i2 = ((sy + py) as usize * ATLAS_W + (sx + x) as usize) * 4;
                            if atlas.rgba[i2..i2 + 4] == ink {
                                x += 1;
                            } else {
                                break;
                            }
                        }
                        let run_len = x - start;
                        assert!(
                            run_len >= 2,
                            "{name} has 1px-thin stroke at local ({start},{py}) in ({rx0}..{rx1}, {ry0}..{ry1})"
                        );
                        total_runs += 1;
                    } else {
                        x += 1;
                    }
                }
            }
            assert!(
                total_runs > 0,
                "no ink runs found in {name} ({rx0}..{rx1}, {ry0}..{ry1})"
            );
        };

        // Emergency exit pictogram: door + running man region (x=4..32, y=1..19)
        // has >=2px thick vertical strokes and balanced vertical margins.
        let exit_ink = rgb(0xf4, 0xff, 0xf6);
        assert_min_run_2px("exit", 4, 32, 1, 19, exit_ink);
        {
            let [sx, sy, _, _] = atlas.rect("exit").unwrap();
            let mut min_y = u32::MAX;
            let mut max_y = 0u32;
            for py in 1..19u32 {
                for px in 1..55u32 {
                    let idx = ((sy + py) as usize * ATLAS_W + (sx + px) as usize) * 4;
                    if atlas.rgba[idx..idx + 4] == exit_ink {
                        min_y = min_y.min(py);
                        max_y = max_y.max(py + 1);
                    }
                }
            }
            let top_m = min_y - 1;
            let bot_m = 19 - max_y;
            assert!(
                top_m.abs_diff(bot_m) <= 1,
                "exit sprite vertical margins unbalanced: top={top_m}, bottom={bot_m}"
            );
        }

        // All 27 hanging signs (sign0U..sign8R): both JP heading and Fusion8 2x English subtitle
        // plus yellow exit badges must have >= 2px wide horizontal runs on every row.
        for (k, s) in SIGNS.iter().enumerate() {
            let fg = if s.yellow {
                rgb(0x14, 0x14, 0x14)
            } else {
                rgb(0xf4, 0xf4, 0xf0)
            };
            for (ad_i, &name) in SIGN_NAMES[k].iter().enumerate() {
                let left = ad_i == 1;
                let tx = if left {
                    40
                } else if !s.yellow {
                    12
                } else {
                    8
                };
                if s.exit_badge {
                    assert_min_run_2px(name, tx, tx + 34, 7, 33, rgb(0xf2, 0xc2, 0x00));
                }
                let tx2 = if s.exit_badge { tx + 40 } else { tx };
                let rx1 = if left { 172 } else { 146 };
                assert_min_run_2px(name, tx2, rx1, 2, 38, fg);
            }
        }

        // Platform, toilet, up, info, infosign, staff, adblank, and shop English labels
        assert_min_run_2px("platsign", 40, 144, 2, 38, rgb(0xf4, 0xf4, 0xf0));
        assert_min_run_2px("toilet", 40, 108, 2, 34, rgb(0xf4, 0xf4, 0xf0));
        assert_min_run_2px("up", 40, 138, 2, 38, rgb(0x14, 0x14, 0x14));
        assert_min_run_2px("info", 46, 188, 0, 40, rgb(0xcf, 0xe0, 0xff));
        assert_min_run_2px("infosign", 94, 126, 2, 30, rgb(0x2f, 0x4f, 0x8f));
        assert_min_run_2px("staff", 40, 94, 2, 22, rgb(0xc8, 0x30, 0x2c));
        assert_min_run_2px("adblank", 7, 121, 7, 121, rgb(0x7a, 0x7a, 0x7a));
        assert_min_run_2px("shop0", 90, 152, 2, 30, rgb(0xf5, 0xe6, 0xc8));
        assert_min_run_2px("shop1", 90, 152, 2, 30, rgb(0xe8, 0xf3, 0xec));
        assert_min_run_2px("shop2", 90, 152, 2, 30, rgb(0xff, 0xff, 0xff));
    }
}
