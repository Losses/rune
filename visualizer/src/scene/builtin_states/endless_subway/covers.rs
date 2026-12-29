//! Album cover art texture bank (24 slots of 64x64 RGBA) for Endless Subway ad frames.
//!
//! Generates 9 procedural placeholder cover styles matching `subway-loop-v12.html`
//! and seamlessly replaces them with real decoded album art from `CoverBytes`.

use std::collections::HashMap;
use std::f32::consts::PI;
use std::mem;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use image::imageops::{FilterType, crop_imm, resize};
use log::error;

use super::glyphs::{TextAlign, draw_ascii};
use crate::scene::rv::CoverBytes;

pub const COVER_N: usize = 24;
pub const COVER_PX: usize = 64;
const LAYER_BYTES: usize = COVER_PX * COVER_PX * 4;

struct CoverItem {
    id: u32,
    picture: Arc<Picture>,
    origin: Origin,
}

/// A cover in the size of a layer.
pub struct Picture {
    rgba: Vec<u8>,
    avg: [f32; 3],
}

/// Where the picture of a cover is from.
enum Origin {
    Placeholder,
    /// The file it was decoded from.
    Album(Arc<Vec<u8>>),
}

impl CoverItem {
    fn is_of(&self, file: &Arc<Vec<u8>>) -> bool {
        matches!(&self.origin, Origin::Album(own) if Arc::ptr_eq(own, file))
    }

    fn is_album(&self) -> bool {
        matches!(self.origin, Origin::Album(_))
    }
}

/// A cover to show, and its picture if it was decoded before.
struct Wanted {
    file: Arc<Vec<u8>>,
    known: Option<Arc<Picture>>,
}

/// Gets the album covers ready for a [`CoverBank`]. They are decoded in a thread of their own, for
/// that takes longer than a frame.
#[derive(Default)]
pub struct CoverLoader {
    last_version: Option<u64>,
    decoding: Option<Decoding>,
}

impl CoverLoader {
    /// Synchronize external album art from `CoverBytes` when `version` changes. The bank changes
    /// when all covers are there.
    ///
    /// Returns `true` if the cover bank contents changed.
    pub fn sync(&mut self, bank: &mut CoverBank, covers: &CoverBytes) -> bool {
        if self.last_version != Some(covers.version) {
            self.last_version = Some(covers.version);
            let files = covers.playing.iter().chain(covers.random.iter());
            let wanted = files.map(|file| Wanted {
                file: Arc::clone(file),
                known: bank.picture_of(file),
            });
            self.decoding = Some(Decoding::start(wanted.collect()));
        }
        let Some(decoding) = &mut self.decoding else {
            return false;
        };
        if !decoding.finished() {
            return false;
        }
        let covers = mem::take(&mut decoding.done);
        self.decoding = None;
        bank.show(covers)
    }
}

/// The covers that a thread decodes, in the order in which they come. The thread ends at its next
/// cover when this goes.
struct Decoding {
    pictures: Receiver<(Arc<Vec<u8>>, Arc<Picture>)>,
    done: Vec<(Arc<Vec<u8>>, Arc<Picture>)>,
}

impl Decoding {
    fn start(wanted: Vec<Wanted>) -> Self {
        let (sender, pictures) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("subway-covers".into())
            .spawn(move || decode_covers(wanted, &sender));
        if let Err(e) = spawned {
            error!("Endless Subway: no thread for the covers: {e}");
        }
        Self {
            pictures,
            done: Vec::with_capacity(COVER_N),
        }
    }

    /// Take what has come. True when nothing more will.
    fn finished(&mut self) -> bool {
        loop {
            match self.pictures.try_recv() {
                Ok(cover) => self.done.push(cover),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => return true,
            }
        }
    }
}

fn decode_covers(wanted: Vec<Wanted>, pictures: &Sender<(Arc<Vec<u8>>, Arc<Picture>)>) {
    let mut sent = 0;
    for Wanted { file, known } in wanted {
        let Some(picture) = known.or_else(|| decode_cover_square(&file).map(Arc::new)) else {
            continue;
        };
        if pictures.send((file, picture)).is_err() {
            return;
        }
        sent += 1;
        if sent == COVER_N {
            return;
        }
    }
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

pub struct CoverBank {
    /// Flat array of `COVER_N` layers, each `COVER_PX * COVER_PX * 4` RGBA8 bytes.
    layers: Vec<u8>,
    layer_avg: [[f32; 3]; COVER_N],
    items: Vec<CoverItem>,
    layer_of: HashMap<u32, usize>,
    layer_item: [Option<u32>; COVER_N],
    layer_use: [u64; COVER_N],
    tick: u64,
    uid: u32,
    cycle: Vec<u32>,
    cyc: usize,
    seed: u32,
    shuffle_rng: Mulberry32,
}

impl CoverBank {
    pub fn new(seed: u32) -> Self {
        let mut bank = Self {
            layers: vec![0u8; COVER_N * LAYER_BYTES],
            layer_avg: [[0.5; 3]; COVER_N],
            items: Vec::with_capacity(COVER_N),
            layer_of: HashMap::with_capacity(COVER_N),
            layer_item: [None; COVER_N],
            layer_use: [0; COVER_N],
            tick: 1,
            uid: 1,
            cycle: Vec::with_capacity(COVER_N),
            cyc: 0,
            seed,
            shuffle_rng: Mulberry32::new(seed ^ 0x9E37_79B9),
        };
        bank.make_placeholders();
        bank.warm_layers();
        bank
    }

    /// Returns `true` when real external album cover art is currently loaded.
    #[cfg(test)]
    #[inline]
    pub fn has_user_covers(&self) -> bool {
        self.items.iter().any(CoverItem::is_album)
    }

    #[cfg(test)]
    pub fn first_id(&self) -> Option<u32> {
        self.items.first().map(|it| it.id)
    }

    /// The picture of a cover that is in the bank. The next song has most covers of the one before.
    pub fn picture_of(&self, file: &Arc<Vec<u8>>) -> Option<Arc<Picture>> {
        let item = self.items.iter().find(|it| it.is_of(file))?;
        Some(Arc::clone(&item.picture))
    }

    /// Put these covers in the place of all others. True if the contents changed.
    fn show(&mut self, covers: Vec<(Arc<Vec<u8>>, Arc<Picture>)>) -> bool {
        if !covers.is_empty() {
            let mut items = Vec::with_capacity(covers.len());
            for (file, picture) in covers {
                items.push(CoverItem {
                    id: self.next_uid(),
                    picture,
                    origin: Origin::Album(file),
                });
            }
            let first_id = items[0].id;
            self.items = items;
            self.reset_layers();
            self.reshuffle(Some(first_id));
            self.warm_layers();
            return true;
        }

        // If external covers were cleared and we previously held user covers, restore placeholders.
        if self.items.iter().any(CoverItem::is_album) {
            self.items.clear();
            self.reset_layers();
            self.make_placeholders();
            self.warm_layers();
            return true;
        }

        false
    }

    /// Return the texture layer index (`0..COVER_N`) for the next cover in the cycle.
    pub fn pick(&mut self) -> i32 {
        if self.items.is_empty() {
            return 0;
        }
        if self.cycle.is_empty() {
            self.reshuffle(None);
        }
        let id = self.cycle[self.cyc % self.cycle.len()];
        self.cyc += 1;
        if self.cyc >= self.cycle.len() {
            self.reshuffle(None);
        }

        let Some(item_idx) = self.items.iter().position(|it| it.id == id) else {
            return 0;
        };

        let layer = match self.layer_of.get(&id).copied() {
            Some(l) if self.layer_item[l] == Some(id) => l,
            _ => {
                // Evict least-recently-used layer
                let mut l = 0usize;
                for k in 1..COVER_N {
                    if self.layer_use[k] < self.layer_use[l] {
                        l = k;
                    }
                }
                if let Some(old_id) = self.layer_item[l] {
                    self.layer_of.remove(&old_id);
                }
                self.layer_item[l] = Some(id);
                self.layer_of.insert(id, l);
                let dst = l * LAYER_BYTES;
                self.layers[dst..dst + LAYER_BYTES]
                    .copy_from_slice(&self.items[item_idx].picture.rgba);
                self.layer_avg[l] = self.items[item_idx].picture.avg;
                l
            }
        };
        self.layer_use[layer] = self.tick;
        self.tick += 1;
        layer as i32
    }

    /// Fetch a normalized RGB texel from `(layer, x, y)`.
    #[inline]
    pub fn fetch_texel(&self, layer: usize, x: usize, y: usize) -> [f32; 3] {
        let l = layer % COVER_N;
        let cx = x.min(COVER_PX - 1);
        let cy = y.min(COVER_PX - 1);
        let idx = l * LAYER_BYTES + (cy * COVER_PX + cx) * 4;
        [
            self.layers[idx] as f32 / 255.0,
            self.layers[idx + 1] as f32 / 255.0,
            self.layers[idx + 2] as f32 / 255.0,
        ]
    }

    /// Return the precomputed average linear-ish RGB color (`0..1`) of a layer.
    #[inline]
    pub fn avg_color(&self, layer: usize) -> [f32; 3] {
        self.layer_avg[layer % COVER_N]
    }

    /// Regenerate all 24 procedural placeholder covers with a new seed (when no user covers are active).
    #[allow(dead_code)]
    pub fn regenerate_placeholders(&mut self, seed: u32) {
        self.seed = seed;
        self.shuffle_rng = Mulberry32::new(seed ^ 0x9E37_79B9);
        if !self.items.iter().any(CoverItem::is_album) {
            self.reset_layers();
            self.make_placeholders();
            self.warm_layers();
        }
    }

    #[inline]
    fn next_uid(&mut self) -> u32 {
        let id = self.uid;
        self.uid = self.uid.wrapping_add(1).max(1);
        id
    }

    fn reset_layers(&mut self) {
        self.layer_of.clear();
        self.layer_item = [None; COVER_N];
        self.layer_use = [0; COVER_N];
        self.tick = 1;
    }

    fn make_placeholders(&mut self) {
        self.items.retain(CoverItem::is_album);
        let mut rng = Mulberry32::new(self.seed ^ 0x0000_C0FE);
        for _ in 0..COVER_N {
            let rgba = generate_placeholder(&mut rng);
            let avg = compute_avg_rgb(&rgba);
            let id = self.next_uid();
            self.items.push(CoverItem {
                id,
                picture: Arc::new(Picture { rgba, avg }),
                origin: Origin::Placeholder,
            });
        }
        self.reshuffle(None);
    }

    fn warm_layers(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let n = self.items.len();
        for l in 0..COVER_N {
            let it = &self.items[l % n];
            let dst = l * LAYER_BYTES;
            self.layers[dst..dst + LAYER_BYTES].copy_from_slice(&it.picture.rgba);
            self.layer_avg[l] = it.picture.avg;
            if l < n {
                self.layer_item[l] = Some(it.id);
                self.layer_of.insert(it.id, l);
                self.layer_use[l] = self.tick;
                self.tick += 1;
            }
        }
    }

    fn reshuffle(&mut self, first: Option<u32>) {
        let mut ids: Vec<u32> = self.items.iter().map(|it| it.id).collect();
        for i in (1..ids.len()).rev() {
            let j = (self.shuffle_rng.next_f32() * (i + 1) as f32).floor() as usize;
            ids.swap(i, j);
        }
        if let Some(f) = first
            && let Some(pos) = ids.iter().position(|&x| x == f)
            && pos > 0
        {
            ids.remove(pos);
            ids.insert(0, f);
        }
        self.cycle = ids;
        self.cyc = 0;
    }
}

// -----------------------------------------------------------------------------
//  Real cover decoding (`image` crate)
// -----------------------------------------------------------------------------

fn decode_cover_square(bytes: &[u8]) -> Option<Picture> {
    if bytes.is_empty() {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let s = w.min(h);
    let sx = (w - s) / 2;
    let sy = (h - s) / 2;
    let cropped = crop_imm(&rgba, sx, sy, s, s).to_image();
    let resized = resize(
        &cropped,
        COVER_PX as u32,
        COVER_PX as u32,
        FilterType::Triangle,
    );
    let rgba = resized.into_raw();
    if rgba.len() != LAYER_BYTES {
        return None;
    }
    let avg = compute_avg_rgb(&rgba);
    Some(Picture { rgba, avg })
}

fn compute_avg_rgb(rgba: &[u8]) -> [f32; 3] {
    let mut sr = 0u64;
    let mut sg = 0u64;
    let mut sb = 0u64;
    let count = (rgba.len() / 4).max(1) as f32;
    for px in rgba.as_chunks::<4>().0 {
        sr += px[0] as u64;
        sg += px[1] as u64;
        sb += px[2] as u64;
    }
    [
        (sr as f32 / count) / 255.0,
        (sg as f32 / count) / 255.0,
        (sb as f32 / count) / 255.0,
    ]
}

// -----------------------------------------------------------------------------
//  Procedural cover generator (all 9 styles from `subway-loop-v12.html`)
// -----------------------------------------------------------------------------

#[inline]
const fn rgb(r: u8, g: u8, b: u8) -> [u8; 4] {
    [r, g, b, 255]
}

const PALS: [[[u8; 4]; 3]; 12] = [
    [
        rgb(0xf2, 0xe8, 0xcf),
        rgb(0xe8, 0x5d, 0x3a),
        rgb(0x1d, 0x35, 0x57),
    ],
    [
        rgb(0x0b, 0x13, 0x2b),
        rgb(0x5b, 0xc0, 0xbe),
        rgb(0xf4, 0xd3, 0x5e),
    ],
    [
        rgb(0xf7, 0xf0, 0xe6),
        rgb(0x3a, 0x6b, 0x35),
        rgb(0xe3, 0xb4, 0x48),
    ],
    [
        rgb(0x1b, 0x1b, 0x1e),
        rgb(0xf2, 0x5f, 0x5c),
        rgb(0xff, 0xe0, 0x66),
    ],
    [
        rgb(0xe9, 0xe3, 0xd5),
        rgb(0x2d, 0x6a, 0x8f),
        rgb(0xc4, 0x45, 0x36),
    ],
    [
        rgb(0x2b, 0x19, 0x3d),
        rgb(0xe9, 0x4f, 0x9a),
        rgb(0x7e, 0xe8, 0xfa),
    ],
    [
        rgb(0xfd, 0xfc, 0xdc),
        rgb(0x00, 0x81, 0xa7),
        rgb(0xf0, 0x71, 0x67),
    ],
    [
        rgb(0x10, 0x18, 0x20),
        rgb(0xf2, 0xaa, 0x4c),
        rgb(0xe8, 0xe8, 0xe8),
    ],
    [
        rgb(0xe0, 0xd7, 0xc6),
        rgb(0x7a, 0x4f, 0x9a),
        rgb(0x3c, 0x9d, 0x6b),
    ],
    [
        rgb(0x14, 0x21, 0x3d),
        rgb(0xfc, 0xa3, 0x11),
        rgb(0xe5, 0xe5, 0xe5),
    ],
    [
        rgb(0xf1, 0xfa, 0xee),
        rgb(0x45, 0x7b, 0x9d),
        rgb(0xe6, 0x39, 0x46),
    ],
    [
        rgb(0x20, 0x20, 0x20),
        rgb(0x9e, 0xf0, 0x1a),
        rgb(0xd9, 0xd9, 0xd9),
    ],
];

const WORDS: [&str; 16] = [
    "MIRA", "HALCYON", "OKU", "NOCTURNE", "TILE", "DRIFT", "AFTER", "LUMEN", "KAGERO", "STATIC",
    "PALE", "ECHO", "NAMI", "SODA", "VOLT", "HUSH",
];

fn generate_placeholder(r: &mut Mulberry32) -> Vec<u8> {
    let s = COVER_PX as f32;
    let mut buf = vec![0u8; LAYER_BYTES];
    let p = PALS[(r.next_f32() * PALS.len() as f32).floor() as usize % PALS.len()];
    let (bg, a, b) = if r.next_f32() < 0.5 {
        (p[0], p[1], p[2])
    } else {
        (p[0], p[2], p[1])
    };
    fill_rect(&mut buf, 0.0, 0.0, s, s, bg);

    let kind = (r.next_f32() * 9.0).floor() as u32;
    match kind {
        0 => {
            // Sun over horizon
            fill_upper_semicircle(&mut buf, s * 0.5, s * 0.62, s * 0.3, a);
            for i in 0..6 {
                let fi = i as f32;
                fill_rect(&mut buf, 0.0, s * 0.62 + fi * 4.0, s, 2.0 + fi * 0.4, b);
            }
        }
        1 => {
            // Concentric rings
            for i in (1..=7).rev() {
                let col = if i % 2 == 1 { a } else { bg };
                let cx = s * (0.3 + r.next_f32() * 0.4);
                fill_circle(&mut buf, cx, s * 0.5, i as f32 * 4.5, col);
            }
        }
        2 => {
            // Rotated stripes
            let n = 4 + (r.next_f32() * 8.0).floor() as i32;
            let ang = ((r.next_f32() * 4.0).floor() * 45.0) * PI / 180.0;
            let cos_a = ang.cos();
            let sin_a = ang.sin();
            let period = s / n as f32;
            let half_bar = period * 0.5;
            for py in 0..COVER_PX {
                let dy = py as f32 + 0.5 - s * 0.5;
                for px in 0..COVER_PX {
                    let dx = px as f32 + 0.5 - s * 0.5;
                    let ry = -dx * sin_a + dy * cos_a;
                    let stripe = (ry / period).floor() as i32;
                    let local = ry - stripe as f32 * period;
                    if stripe >= -n && stripe < n && local >= 0.0 && local < half_bar {
                        let col = if stripe.rem_euclid(2) == 1 { a } else { b };
                        set_px(&mut buf, px as i32, py as i32, col);
                    }
                }
            }
        }
        3 => {
            // Dot grid
            let n = 4 + (r.next_f32() * 5.0).floor() as usize;
            let cell = s / n as f32;
            for y in 0..n {
                for x in 0..n {
                    let col = if r.next_f32() < 0.15 { b } else { a };
                    let rad = cell * (0.18 + 0.25 * r.next_f32());
                    fill_circle(
                        &mut buf,
                        (x as f32 + 0.5) * cell,
                        (y as f32 + 0.5) * cell,
                        rad,
                        col,
                    );
                }
            }
        }
        4 => {
            // 3-layer mountains
            let mut ridge = [0.0f32; 9];
            for layer in 0..3 {
                let mut y = s * (0.45 + layer as f32 * 0.15);
                for slot in &mut ridge {
                    y += (r.next_f32() - 0.5) * 12.0;
                    *slot = y;
                }
                let (col, alpha) = match layer {
                    1 => (a, 255u8),
                    2 => (b, 255u8),
                    _ => (a, 0x88u8),
                };
                for px in 0..COVER_PX {
                    let fx = px as f32 + 0.5;
                    let seg = ((fx / 8.0).floor() as usize).min(7);
                    let t = (fx - seg as f32 * 8.0) / 8.0;
                    let ry = ridge[seg] + (ridge[seg + 1] - ridge[seg]) * t;
                    let y_start = (ry.floor() as i32).max(0) as usize;
                    for py in y_start..COVER_PX {
                        if alpha == 255 {
                            set_px(&mut buf, px as i32, py as i32, col);
                        } else {
                            blend_px(&mut buf, px as i32, py as i32, col, alpha);
                        }
                    }
                }
            }
        }
        5 => {
            // Big letter
            let ch = (b'A' + ((r.next_f32() * 26.0).floor() as u8 % 26)) as char;
            let mut s_buf = [0u8; 4];
            let s_str = ch.encode_utf8(&mut s_buf);
            draw_ascii(
                &mut buf,
                COVER_PX,
                COVER_PX,
                s_str,
                (s * 0.5) as i32,
                (s * 0.55 + 22.0) as i32,
                54,
                a,
                TextAlign::Center,
                0,
            );
        }
        6 => {
            // Random blocks
            for _ in 0..7 {
                let col = if r.next_f32() < 0.5 { a } else { b };
                let bw = 8.0 + r.next_f32() * 30.0;
                let bh = 8.0 + r.next_f32() * 30.0;
                let bx = r.next_f32() * (s - bw);
                let by = r.next_f32() * (s - bh);
                fill_rect(&mut buf, bx, by, bw, bh, col);
            }
        }
        7 => {
            // Sine waves + moon
            for i in 0..7 {
                let fi = i as f32;
                let mut prev = (0.0f32, 8.0 + fi * 8.0 + fi.sin() * 3.0);
                let mut x = 2.0f32;
                while x <= s {
                    let cur = (x, 8.0 + fi * 8.0 + (x * 0.15 + fi).sin() * 3.0);
                    stroke_seg(&mut buf, prev.0, prev.1, cur.0, cur.1, 3.0, a);
                    prev = cur;
                    x += 2.0;
                }
            }
            fill_circle(&mut buf, s * 0.75, s * 0.25, 7.0, b);
        }
        _ => {
            // Portrait silhouette
            fill_circle(&mut buf, s * 0.5, s * 0.4, s * 0.17, a);
            fill_upper_ellipse(&mut buf, s * 0.5, s * 0.95, s * 0.32, s * 0.3, a);
            fill_rect(&mut buf, 0.0, 0.0, s, 6.0, b);
        }
    }

    // Optional title word band (75% chance)
    if r.next_f32() < 0.75 {
        let col = if r.next_f32() < 0.5 { bg } else { b };
        let px = 8 + (r.next_f32() * 4.0).floor() as i32;
        let left = r.next_f32() < 0.5;
        let w1 = WORDS[(r.next_f32() * WORDS.len() as f32).floor() as usize % WORDS.len()];
        let title = if r.next_f32() < 0.4 {
            let w2 = WORDS[(r.next_f32() * WORDS.len() as f32).floor() as usize % WORDS.len()];
            format!("{w1} {w2}")
        } else {
            w1.to_owned()
        };
        let tx = if left { 4 } else { COVER_PX as i32 / 2 };
        let ty = if r.next_f32() < 0.5 {
            12
        } else {
            COVER_PX as i32 - 5
        };
        draw_ascii(
            &mut buf,
            COVER_PX,
            COVER_PX,
            &title,
            tx,
            ty,
            px,
            col,
            if left {
                TextAlign::Left
            } else {
                TextAlign::Center
            },
            COVER_PX as i32 - 6,
        );
    }

    buf
}

#[inline]
fn set_px(buf: &mut [u8], x: i32, y: i32, c: [u8; 4]) {
    if x < 0 || y < 0 || x >= COVER_PX as i32 || y >= COVER_PX as i32 {
        return;
    }
    let idx = (y as usize * COVER_PX + x as usize) * 4;
    buf[idx..idx + 4].copy_from_slice(&c);
}

#[inline]
fn blend_px(buf: &mut [u8], x: i32, y: i32, c: [u8; 4], alpha: u8) {
    if x < 0 || y < 0 || x >= COVER_PX as i32 || y >= COVER_PX as i32 {
        return;
    }
    let idx = (y as usize * COVER_PX + x as usize) * 4;
    let a = alpha as u32;
    let ia = 255 - a;
    buf[idx] = ((c[0] as u32 * a + buf[idx] as u32 * ia) / 255) as u8;
    buf[idx + 1] = ((c[1] as u32 * a + buf[idx + 1] as u32 * ia) / 255) as u8;
    buf[idx + 2] = ((c[2] as u32 * a + buf[idx + 2] as u32 * ia) / 255) as u8;
    buf[idx + 3] = 255;
}

fn fill_rect(buf: &mut [u8], x: f32, y: f32, w: f32, h: f32, c: [u8; 4]) {
    let x0 = (x.floor() as i32).max(0);
    let y0 = (y.floor() as i32).max(0);
    let x1 = ((x + w).ceil() as i32).min(COVER_PX as i32);
    let y1 = ((y + h).ceil() as i32).min(COVER_PX as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            set_px(buf, px, py, c);
        }
    }
}

fn fill_circle(buf: &mut [u8], cx: f32, cy: f32, r: f32, c: [u8; 4]) {
    let x0 = ((cx - r).floor() as i32).max(0);
    let y0 = ((cy - r).floor() as i32).max(0);
    let x1 = ((cx + r).ceil() as i32 + 1).min(COVER_PX as i32);
    let y1 = ((cy + r).ceil() as i32 + 1).min(COVER_PX as i32);
    let r2 = r * r;
    for py in y0..y1 {
        let dy = py as f32 + 0.5 - cy;
        for px in x0..x1 {
            let dx = px as f32 + 0.5 - cx;
            if dx * dx + dy * dy <= r2 {
                set_px(buf, px, py, c);
            }
        }
    }
}

fn fill_upper_semicircle(buf: &mut [u8], cx: f32, cy: f32, r: f32, c: [u8; 4]) {
    let x0 = ((cx - r).floor() as i32).max(0);
    let y0 = ((cy - r).floor() as i32).max(0);
    let x1 = ((cx + r).ceil() as i32 + 1).min(COVER_PX as i32);
    let y1 = (cy.ceil() as i32).min(COVER_PX as i32);
    let r2 = r * r;
    for py in y0..y1 {
        let dy = py as f32 + 0.5 - cy;
        if dy > 0.0 {
            continue;
        }
        for px in x0..x1 {
            let dx = px as f32 + 0.5 - cx;
            if dx * dx + dy * dy <= r2 {
                set_px(buf, px, py, c);
            }
        }
    }
}

fn fill_upper_ellipse(buf: &mut [u8], cx: f32, cy: f32, rx: f32, ry: f32, c: [u8; 4]) {
    let x0 = ((cx - rx).floor() as i32).max(0);
    let y0 = ((cy - ry).floor() as i32).max(0);
    let x1 = ((cx + rx).ceil() as i32 + 1).min(COVER_PX as i32);
    let y1 = (cy.ceil() as i32).min(COVER_PX as i32);
    for py in y0..y1 {
        let dy = (py as f32 + 0.5 - cy) / ry;
        if dy > 0.0 {
            continue;
        }
        for px in x0..x1 {
            let dx = (px as f32 + 0.5 - cx) / rx;
            if dx * dx + dy * dy <= 1.0 {
                set_px(buf, px, py, c);
            }
        }
    }
}

fn stroke_seg(buf: &mut [u8], ax: f32, ay: f32, bx: f32, by: f32, lw: f32, c: [u8; 4]) {
    let half = lw * 0.5;
    let half2 = half * half;
    let vx = bx - ax;
    let vy = by - ay;
    let len2 = vx * vx + vy * vy;
    let pad = half + 1.0;
    let x0 = ((ax.min(bx) - pad).floor() as i32).max(0);
    let y0 = ((ay.min(by) - pad).floor() as i32).max(0);
    let x1 = ((ax.max(bx) + pad).ceil() as i32 + 1).min(COVER_PX as i32);
    let y1 = ((ay.max(by) + pad).ceil() as i32 + 1).min(COVER_PX as i32);
    let inv_len2 = if len2 > 1e-6 { 1.0 / len2 } else { 0.0 };
    for py in y0..y1 {
        let sy = py as f32 + 0.5;
        for px in x0..x1 {
            let sx = px as f32 + 0.5;
            let t = (((sx - ax) * vx + (sy - ay) * vy) * inv_len2).clamp(0.0, 1.0);
            let dx = sx - (ax + vx * t);
            let dy = sy - (ay + vy * t);
            if dx * dx + dy * dy <= half2 {
                set_px(buf, px, py, c);
            }
        }
    }
}
