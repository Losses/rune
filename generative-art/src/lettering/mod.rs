//! Lettering from a fixed set of glyph outlines.
//!
//! Covers draw text only from the built-in words ([`words`]), digits and Latin letters. Their
//! outlines are taken from the LINE Seed fonts (SIL Open Font License, see `OFL.txt` next to
//! this file) and stored in `glyphs.bin`. `examples/extract_glyphs.rs` writes that file again
//! from the fonts, with exactly the glyphs the word list needs; run it after changing a word.
//!
//! `glyphs.bin` holds five faces, in the order of [`Face`]. All numbers are little endian:
//!
//! ```text
//! "GAGL", version (u8, 1), face count (u8, 5)
//! for each face: glyph count (u16), then for each glyph in character order:
//!     character (u32), advance in font units (u16), outline offset (u32)
//! outline length (u32), then the outlines
//! ```
//!
//! An outline is its verb count (varint), the verbs four to a byte from the low bits up (0 move,
//! 1 line, 2 quadratic curve, 3 close), then its points as zigzag varints, each the difference
//! from the previous point, x before y. A move or a line has one point, a curve two. Advances
//! are in font units, 1000 to the em. Points are in half units, 2000 to the em, because the
//! on-curve points TrueType leaves implied lie halfway between two others. Y goes up from the
//! baseline.

mod words;

use crate::canvas::Pen;
use crate::params::Language;

/// One built-in word in every language a cover can be lettered in. A `|` marks a line break.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    /// The name the audio analysis uses, such as `night` or `drum_and_bass`.
    pub id: &'static str,
    /// In capital letters.
    pub english: &'static str,
    /// In Traditional characters.
    pub chinese: &'static str,
    pub japanese: &'static str,
    pub korean: &'static str,
}

impl Word {
    /// The word in one language.
    pub fn text(&self, language: Language) -> &'static str {
        match language {
            Language::Chinese => self.chinese,
            Language::Japanese => self.japanese,
            Language::Korean => self.korean,
            Language::English => self.english,
        }
    }
}

/// Every built-in word.
pub fn words() -> &'static [Word] {
    &words::WORDS
}

/// The built-in word with this id.
pub fn word(id: &str) -> Option<&'static Word> {
    words().iter().find(|w| w.id == id)
}

const DATA: &[u8] = include_bytes!("glyphs.bin");
const MAGIC: &[u8] = b"GAGL";
const VERSION: u8 = 1;
const ENTRY: usize = 10;
/// Font units to the em, for advances.
const EM: f32 = 1000.0;
/// Outline steps to the em.
const OUTLINE_EM: f32 = 2000.0;

/// A set of glyphs in one design and weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Face {
    /// Traditional Chinese characters, extra bold.
    Chinese,
    /// Kanji and kana, extra bold.
    Japanese,
    /// Hangul syllables, bold (the heaviest weight there is).
    Korean,
    /// Printable ASCII (all but the backtick) with `♯` and `♭`, heavy.
    Latin,
    /// The same characters as [`Face::Latin`], bold.
    LatinBold,
}

const FACES: usize = 5;

impl Face {
    /// The face that letters a language, Latin characters aside.
    pub(crate) fn of(language: Language) -> Self {
        match language {
            Language::Chinese => Face::Chinese,
            Language::Japanese => Face::Japanese,
            Language::Korean => Face::Korean,
            Language::English => Face::Latin,
        }
    }
}

/// The glyph tables of every face.
pub(crate) struct Glyphs {
    tables: [&'static [u8]; FACES],
    outlines: &'static [u8],
}

/// One glyph: how far it moves the pen, and its outline.
#[derive(Clone, Copy)]
pub(crate) struct Glyph {
    /// In ems.
    pub advance: f32,
    outline: &'static [u8],
}

impl Glyphs {
    /// The built-in glyphs.
    pub(crate) fn new() -> Self {
        Self::parse(DATA).expect("the built-in glyph data is well formed")
    }

    fn parse(data: &'static [u8]) -> Option<Self> {
        let rest = data.strip_prefix(MAGIC)?;
        let (&version, rest) = rest.split_first()?;
        let (&faces, mut rest) = rest.split_first()?;
        if version != VERSION || usize::from(faces) != FACES {
            return None;
        }
        let mut tables: [&'static [u8]; FACES] = [&[]; FACES];
        for table in &mut tables {
            let count = usize::from(u16::from_le_bytes(rest.get(..2)?.try_into().ok()?));
            *table = rest.get(2..2 + count * ENTRY)?;
            rest = &rest[2 + count * ENTRY..];
        }
        let len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let outlines = rest.get(4..4 + len)?;
        Some(Self { tables, outlines })
    }

    /// The glyph for `ch` in `face`.
    pub(crate) fn get(&self, face: Face, ch: char) -> Option<Glyph> {
        let table = self.tables[face as usize];
        let entry = |i: usize| &table[i * ENTRY..(i + 1) * ENTRY];
        let code =
            |i: usize| u32::from_le_bytes([entry(i)[0], entry(i)[1], entry(i)[2], entry(i)[3]]);
        let (mut lo, mut hi) = (0, table.len() / ENTRY);
        while lo < hi {
            let mid = (lo + hi) / 2;
            match code(mid).cmp(&u32::from(ch)) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let e = entry(mid);
                    let advance = u16::from_le_bytes([e[4], e[5]]);
                    let offset = u32::from_le_bytes([e[6], e[7], e[8], e[9]]) as usize;
                    return Some(Glyph {
                        advance: f32::from(advance) / EM,
                        outline: self.outlines.get(offset..)?,
                    });
                }
            }
        }
        None
    }

    /// The glyph that letters `ch` in a line set in `face`: Latin letters, digits, signs, `♯`
    /// and `♭` come from `latin`.
    fn for_char(&self, ch: char, face: Face, latin: Face) -> Option<Glyph> {
        let from = if ch.is_ascii() || ch == '♯' || ch == '♭' {
            latin
        } else {
            face
        };
        self.get(from, ch)
    }

    /// The width of a line in ems, the sum of its glyphs' advances. A character without a glyph
    /// takes no room.
    pub(crate) fn width(&self, text: &str, face: Face, latin: Face) -> f32 {
        text.chars()
            .filter_map(|ch| self.for_char(ch, face, latin))
            .map(|g| g.advance)
            .sum()
    }

    /// Adds the outlines of a line to `pen`, the left end of its baseline at `x, y` and `size`
    /// pixels to the em.
    #[expect(
        clippy::too_many_arguments,
        reason = "one line of text and where it goes"
    )]
    pub(crate) fn trace(
        &self,
        pen: &mut Pen,
        text: &str,
        face: Face,
        latin: Face,
        x: f32,
        y: f32,
        size: f32,
    ) {
        let mut x = x;
        for g in text.chars().filter_map(|ch| self.for_char(ch, face, latin)) {
            g.trace(pen, x, y, size);
            x += g.advance * size;
        }
    }
}

impl Glyph {
    /// Adds the outline to `pen` with its origin at `x, y` and `size` pixels to the em. Font y
    /// goes up and pen y goes down.
    pub(crate) fn trace(&self, pen: &mut Pen, x: f32, y: f32, size: f32) {
        let s = size / OUTLINE_EM;
        let mut r = Reader {
            data: self.outline,
            at: 0,
        };
        let count = r.varint() as usize;
        let verbs = r.take(count.div_ceil(4));
        let (mut px, mut py) = (0i32, 0i32);
        let mut point = |r: &mut Reader| {
            px += r.zigzag();
            py += r.zigzag();
            (x + px as f32 * s, y - py as f32 * s)
        };
        for i in 0..count {
            match verbs.get(i / 4).map_or(3, |v| v >> (i % 4 * 2) & 3) {
                0 => {
                    let (a, b) = point(&mut r);
                    pen.move_to(a, b);
                }
                1 => {
                    let (a, b) = point(&mut r);
                    pen.line_to(a, b);
                }
                2 => {
                    let (cx, cy) = point(&mut r);
                    let (a, b) = point(&mut r);
                    pen.quad_to(cx, cy, a, b);
                }
                _ => pen.close(),
            }
        }
    }
}

/// Reads varints from an outline. Past the end it reads zeros.
struct Reader {
    data: &'static [u8],
    at: usize,
}

impl Reader {
    fn take(&mut self, n: usize) -> &'static [u8] {
        let end = (self.at + n).min(self.data.len());
        let out = &self.data[self.at.min(end)..end];
        self.at = end;
        out
    }

    fn varint(&mut self) -> u32 {
        let mut v = 0u32;
        for shift in (0..32).step_by(7) {
            let Some(&b) = self.data.get(self.at) else {
                break;
            };
            self.at += 1;
            v |= u32::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                break;
            }
        }
        v
    }

    fn zigzag(&mut self) -> i32 {
        let v = self.varint();
        (v >> 1) as i32 ^ -((v & 1) as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use tiny_skia::Rect;

    fn bounds(face: Face, ch: char) -> Rect {
        let g = Glyphs::new().get(face, ch).expect("glyph");
        let mut pen = Pen::new();
        // one pixel to a font unit, baseline at the origin
        g.trace(&mut pen, 0.0, 0.0, EM);
        pen.finish().expect("outline").bounds()
    }

    #[test]
    fn every_word_has_its_glyphs_in_every_language() {
        let glyphs = Glyphs::new();
        let mut missing = Vec::new();
        for w in words() {
            for lang in [
                Language::Chinese,
                Language::Japanese,
                Language::Korean,
                Language::English,
            ] {
                for ch in w.text(lang).chars().filter(|&c| c != '|') {
                    if glyphs.for_char(ch, Face::of(lang), Face::Latin).is_none() {
                        missing.push(format!("{} {lang:?} {ch}", w.id));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "no glyph for: {}", missing.join(", "));
    }

    #[test]
    fn word_ids_are_unique() {
        let mut ids: Vec<&str> = words().iter().map(|w| w.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), before);
    }

    #[test]
    fn every_printable_latin_character_and_both_accidentals_have_glyphs() {
        let glyphs = Glyphs::new();
        for face in [Face::Latin, Face::LatinBold] {
            for ch in (' '..='~').filter(|&c| c != '`').chain(['♯', '♭']) {
                assert!(glyphs.get(face, ch).is_some(), "{face:?} has no {ch:?}");
            }
        }
    }

    #[test]
    fn outlines_decode_to_the_shapes_in_the_fonts() {
        // the capital I of the heavy Latin face is one upright bar on the baseline
        let i = bounds(Face::Latin, 'I');
        assert_eq!(
            [i.left(), i.top(), i.right(), i.bottom()],
            [64.0, -734.0, 292.0, 0.0]
        );
        // a full-width character fills the em, above and a little below the baseline
        let night = bounds(Face::Chinese, '夜');
        assert_eq!(
            [night.left(), night.top(), night.right(), night.bottom()],
            [17.0, -858.0, 977.0, 89.0]
        );
        let glyphs = Glyphs::new();
        assert_eq!(
            glyphs.get(Face::Chinese, '夜').map(|g| g.advance),
            Some(1.0)
        );
        let night = glyphs.width("NIGHT", Face::Latin, Face::Latin);
        assert!((night - 3.494).abs() < 1e-5, "{night}");
    }

    #[test]
    fn a_line_mixes_latin_glyphs_into_a_language_face() {
        let glyphs = Glyphs::new();
        let latin = glyphs.width("R&B", Face::Latin, Face::Latin);
        assert_eq!(glyphs.width("R&B", Face::Korean, Face::Latin), latin);
        assert!(glyphs.get(Face::Korean, 'R').is_none());
    }
}
