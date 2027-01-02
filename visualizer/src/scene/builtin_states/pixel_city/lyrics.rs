//! The song's lyrics as part of the city: each line gets a place along a street ahead of the build
//! front, where it is projected on the ground or stands as letters, and lights up as it is sung.
//! What would be built over it waits until the line is over. Now and then a line that the song
//! repeats is towed by a plane instead.

use std::collections::{HashMap, HashSet};
use std::mem;
use std::sync::Arc;

use crate::lyrics::{LINE_LETTERS, LyricLine, LyricStyle, LyricWord, SONG_LINES, SongLyrics};
use crate::scene::rv::CpuSurface;

use super::CAMERA_PACE;
use super::palette::*;
use super::schedule::{SkyKind, SkyObj, Timeline};
use super::world::{A_RAIL, CAT_NONE, CellData, K_ROAD, K_WATER, LayoutCache};

/// Height of the font. A row of letters is as deep on the ground as a cell, and twelve font pixels
/// are as long as one.
const EM: i32 = 12;
/// Fewest and most cells in the longest row.
const ROW_CELLS: (i32, i32) = (3, 8);
/// Cells in a row that would be cut by the edge of the picture if it was longer.
const CUT_CELLS: i32 = 2;
/// From here on a site is so bad that the letters are cut by the edge, or worse.
const CUT: f32 = 10_000.0;
/// Words in scraps are as bad as letters that are cut by the edge for this many pixels.
const TORN: f32 = CUT + 40.0 * 1000.0;
/// Most rows of a line at a time; a longer line comes in parts.
const MAX_ROWS: usize = 2;
/// Smaller pictures than this have room for one row at a time.
const TWO_ROWS: (i32, i32) = (96, 130);
/// From one row of standing letters to the next.
const STANDING_PITCH: i32 = EM + 2;
/// Art pixels a font pixel of a standing letter is tall.
const STANDING_RISE: f32 = 1.2;
/// Font pixels from the edge of the pavement to standing letters.
const SET_BACK: f32 = 3.0;
/// Shorter than this, a line shares its place with its neighbour.
const SHORT: f32 = 1.6;
/// Less time than this is none: the words are not timed apart, or the next line begins before they
/// are sung.
const NONE: f32 = 0.3;
/// Longest a line stays lit without another.
const LONGEST: f32 = 7.0;
/// What lands sooner than this can be seen on its way down.
const LANDS: f32 = 0.8;
/// A line gets its place this long before it is sung: before anything stands there, and once the
/// build front is known.
const AHEAD: f32 = 9.0;
/// Its place is looked at again this long before it is sung, when the camera's way is surer.
const AGAIN: f32 = 1.9;
/// Longest line a plane tows, and the least time between two of them.
const TOWED_ROW: i32 = 12 * EM;
const TOWED_EVERY: f32 = 20.0;
/// Most lines drawn at a time.
const MAX_TILES: usize = 4;
/// Texels per font pixel, and font pixels around the letters, of a line's tile.
const FINE: usize = 3;
const MARGIN: i32 = 7;
/// Letters should be this far from the edge of the picture, if there is room.
const EDGE: f32 = 8.0;
/// Parts shorter than this are too short to read.
const PART: f32 = 1.1;
/// A line that goes on into a break can leave this long after it was sung.
const REST: f32 = 1.5;
/// A cell and the four beside it.
const BESIDE: [(i32, i32); 5] = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];
/// How far the glow reaches, in font pixels.
const GLOW: i32 = 3;
/// How dark it is right around letters that lie over a building or a tree.
const COVERED: f32 = 0.8;
/// The shadow of projected letters by day: how dark it is, its colour, and how far a step of it
/// falls to the lower right, in art pixels.
const SHADOW: f32 = 0.85;
const SHADOW_TINT: [f32; 3] = [0.1, 0.13, 0.3];
const SHADOW_STEP: [f32; 2] = [0.45, -0.5];
/// How dark it is at night around projected letters that lie over a building or a tree.
const DUSK: f32 = 0.88;

// ---- The font ----

const ENTRY: usize = 12;

#[derive(Clone, Copy)]
struct Glyph {
    advance: i32,
    width: i32,
    height: i32,
    left: i32,
    /// Height of its lowest row over the lowest of the font.
    low: i32,
    bits: &'static [u8],
}

fn font_u32(font: &[u8], at: usize) -> Option<usize> {
    let bytes = font.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes) as usize)
}

fn glyph(c: char) -> Option<Glyph> {
    glyph_in(crate::assets::pixel_font()?, c)
}

fn glyph_in(font: &'static [u8], c: char) -> Option<Glyph> {
    let count = font_u32(font, 0)?;
    // Split once so all entry offsets are bounded by the validated table size.
    let (table, bitmaps) = font.get(4..)?.split_at_checked(count.checked_mul(ENTRY)?)?;
    let (entries, _) = table.as_chunks::<ENTRY>();
    let index = entries
        .binary_search_by_key(&(c as u32), |e| {
            u32::from_le_bytes([e[0], e[1], e[2], e[3]])
        })
        .ok()?;
    let entry = &entries[index];
    let bits = font_u32(entry, 4)?;
    let [advance, width, height, place] = [entry[8], entry[9], entry[10], entry[11]].map(i32::from);
    let bytes = (width as usize).div_ceil(8).checked_mul(height as usize)?;
    Some(Glyph {
        advance,
        width,
        height,
        left: place >> 4,
        low: place & 15,
        bits: bitmaps.get(bits..bits.checked_add(bytes)?)?,
    })
}

impl Glyph {
    /// `(x, height over the lowest row)` of every set pixel.
    fn pixels(self) -> impl Iterator<Item = (i32, i32)> {
        let stride = (self.width as usize).div_ceil(8);
        (0..self.height).flat_map(move |row| {
            (0..self.width).filter_map(move |x| {
                let byte = self.bits[row as usize * stride + x as usize / 8];
                ((byte >> (7 - x % 8)) & 1 == 1)
                    .then_some((self.left + x, self.low + self.height - 1 - row))
            })
        })
    }
}

// ---- Setting the lines ----

/// One character of a row, set in font pixels.
struct Letter {
    x: i32,
    glyph: Glyph,
    /// When it is sung.
    sung: f32,
}

struct Row {
    letters: Vec<Letter>,
    width: i32,
    /// What it is set from, with the blanks around it.
    text: Vec<Timed>,
}

struct Line {
    start: f32,
    end: f32,
    /// When it may leave before its end, if that is in a break. Only for a line without times of its
    /// words: with them a last word may be held until the end.
    rest: Option<f32>,
    rows: Vec<Row>,
    towed: bool,
    site: Option<Site>,
    /// Its place has been looked at again.
    sure: bool,
}

impl Line {
    /// How long it takes to come and to go: less for a short line.
    fn quick(&self) -> f32 {
        ((self.end - self.start) / 4.0).clamp(0.4, 1.0)
    }

    /// How far it has gone after its end.
    fn gone(&self, now: f32) -> f32 {
        let quick = self.quick();
        ((now - self.end - 0.2 * quick) / (0.9 * quick)).clamp(0.0, 1.0)
    }

    /// Whether some of it can be seen.
    fn is_lit(&self, now: f32) -> bool {
        now >= self.start - 1.3 * self.quick() && self.gone(now) < 1.0
    }
}

/// A character of the font, when it is sung, and for the first of a word with a time of its own, how
/// long nothing was sung before it.
type Timed = (char, Glyph, f32, Option<f32>);

/// Words that belong to the one after them.
const LEANING: &[&str] = &[
    "a", "an", "the", "of", "in", "on", "at", "to", "for", "with", "by", "from", "as", "into",
    "and", "or", "but", "if", "than", "my", "your", "his", "her", "its", "our", "their", "this",
    "that", "i", "i'm", "i'll", "i've", "i'd", "you", "we", "he", "she", "they", "it's", "is",
    "are", "was", "be", "don't", "can't", "not", "no", "every", "each", "some", "any", "all", "so",
    "very", "more", "like", "when", "where", "who", "that's", "there", "there's",
];

/// How bad it is to break a row before character `at`, in font pixels of unevenness.
fn break_cost(text: &[Timed], at: usize) -> i32 {
    #[derive(PartialEq)]
    enum Kind {
        Latin,
        Hiragana,
        Katakana,
        Kanji,
        Other,
    }
    let kind = |c: char| match c {
        '\u{3041}'..='\u{309f}' => Kind::Hiragana,
        '\u{30a0}'..='\u{30ff}' => Kind::Katakana,
        '々' | '\u{3400}'..='\u{9fff}' => Kind::Kanji,
        _ if c.is_alphanumeric() || c == '\'' || c == '’' => Kind::Latin,
        _ => Kind::Other,
    };
    let (a, b) = (text[at - 1].0, text[at].0);
    if a == ' ' || b == ' ' {
        let word = |text: &mut dyn Iterator<Item = char>| -> String {
            let word = text.skip_while(|&c| c == ' ');
            let word = word.take_while(|&c| kind(c) == Kind::Latin);
            word.map(|c| if c == '’' { '\'' } else { c })
                .flat_map(char::to_lowercase)
                .collect()
        };
        let mut before = text[..at].iter().rev().map(|t| t.0);
        let ends = before.clone().find(|&c| c != ' ');
        if ends.is_some_and(|c| ",.;:!?、。，！？…)）」』".contains(c)) {
            return -80;
        }
        let last: String = word(&mut before).chars().rev().collect();
        let next = word(&mut text[at..].iter().map(|t| t.0));
        let leans = |word: &str| LEANING.contains(&word);
        return match (leans(&last), leans(&next)) {
            (true, _) => 10,
            (false, true) => -60,
            (false, false) => -45,
        };
    }
    if "ぁぃぅぇぉっゃゅょァィゥェォッャュョー々、。，」』）,.)!?！？…".contains(b)
        || "「『（(".contains(a)
    {
        return 200;
    }
    if "、。，！？!?…」』）".contains(a) || "「『（(".contains(b) {
        return -60;
    }
    match (kind(a), kind(b)) {
        (Kind::Latin, Kind::Latin) => 200,
        (Kind::Katakana, Kind::Katakana) => 90,
        (Kind::Kanji, Kind::Kanji) => 60,
        (Kind::Kanji, Kind::Hiragana) => 40,
        (Kind::Hiragana, Kind::Hiragana) => 28,
        (Kind::Katakana, Kind::Hiragana) => 24,
        // After a particle a new part of the sentence begins.
        (Kind::Hiragana, _) if "はがをにでともへて".contains(a) => -25,
        _ => 0,
    }
}

/// Whether a break before character `at` is in a word, as far as the letters tell.
fn cuts_word(text: &[Timed], at: usize) -> bool {
    let (a, b) = (text[at - 1].0, text[at].0);
    // What follows a word written in kanji ends it, unless it is a particle.
    let ends = matches!(a, '々' | '\u{3400}'..='\u{9fff}')
        && matches!(b, '\u{3041}'..='\u{309f}')
        && !"はがをにでともへのやよ".contains(b);
    ends || break_cost(text, at) >= 90
}

fn width(text: &[Timed]) -> i32 {
    text.iter().map(|(_, g, ..)| g.advance).sum()
}

/// When the first letter of `text` is sung.
fn begins(text: &[Timed]) -> Option<f32> {
    text.iter().find(|t| t.0 != ' ').map(|t| t.2)
}

/// Whether both sides of a cut before character `at` can be read while they are sung, until `end`.
fn leaves_time(text: &[Timed], at: usize, end: f32) -> bool {
    let ends = begins(text).zip(begins(&text[at..]));
    ends.is_some_and(|(first, next)| next - first >= PART && end - next >= PART)
}

fn trim(mut text: &[Timed]) -> &[Timed] {
    while let [(' ', ..), rest @ ..] = text {
        text = rest;
    }
    while let [rest @ .., (' ', ..)] = text {
        text = rest;
    }
    text
}

/// How long the rows may be in a picture, in font pixels.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fit {
    /// Of a line beside a street, with the blank column after the last letter.
    row: i32,
    /// How many of them there may be at a time.
    rows: usize,
    towed: i32,
}

impl Fit {
    /// For `(width, height)` art pixels that are seen. A cell is 16 of them across and 8 up, and
    /// so far the second row is shifted; the camera moves on while a line is sung. A banner flies on
    /// and up while its line is sung, a pixel for every two, so it has less room. Both go in steps,
    /// since the lines are set anew when they change.
    fn of((width, height): (usize, usize)) -> Self {
        let [width, height] = [width, height].map(|n| i32::try_from(n.min(1 << 16)).unwrap_or(0));
        let towed = (width - 100).min(2 * height - 158).clamp(0, TOWED_ROW);
        let two = width >= TWO_ROWS.0 && height >= TWO_ROWS.1;
        let above = if two { 34 } else { 17 };
        let cells = ((width - 28) / 16 - 1).min((height * 17 / 20 - 64 - above) / 8);
        Self {
            row: cells.clamp(ROW_CELLS.0, ROW_CELLS.1) * EM + 1,
            rows: if two { MAX_ROWS } else { 1 },
            towed: towed / (2 * EM) * (2 * EM),
        }
    }
}

impl Fit {
    /// Ever less room, down to the shortest rows, and last to [`CUT_CELLS`].
    fn shorter(self) -> impl Iterator<Item = Self> {
        let least = ROW_CELLS.0;
        let cells = self.row / EM;
        let two = [cells - 2, cells - 4, least].map(|c| (c.max(least), self.rows));
        let mut before = (cells, self.rows);
        two.into_iter()
            .chain([(least, 1), (CUT_CELLS, 1)])
            .filter(move |&next| mem::replace(&mut before, next) != next)
            .map(move |(cells, rows)| Self {
                row: cells * EM + 1,
                rows,
                ..self
            })
    }
}

/// Break `text` into rows no longer than `longest`, where it reads best and as even as that
/// allows. With each row comes how bad the break before it is.
fn break_rows(text: &[Timed], longest: i32) -> Vec<(Row, i32)> {
    /// A row more costs as much as this unevenness.
    const ROW: i32 = 70;
    let text = trim(text);
    let total = width(text);
    let aim = total / ((total + longest - 1) / longest).max(1);
    // For each character: the least cost of the rows before it, and where the last of them begins.
    let mut best: Vec<(i32, usize)> = vec![(0, 0)];
    for to in 1..=text.len() {
        let here = if to < text.len() {
            break_cost(text, to)
        } else {
            0
        };
        let from = (0..to).rev().map_while(|from| {
            let w = width(trim(&text[from..to]));
            // One character fits, however wide it is.
            let cost = best[from].0.saturating_add((w - aim).abs() + ROW + here);
            (w <= longest || from + 1 == to).then_some((cost, from))
        });
        best.push(from.min().unwrap_or((i32::MAX, to - 1)));
    }
    let mut rows = Vec::new();
    let mut to = text.len();
    while to > 0 {
        let from = best[to].1;
        let row = trim(&text[from..to]);
        if !row.is_empty() {
            let before = if from > 0 { break_cost(text, from) } else { 0 };
            let row = Row {
                text: text[from..to].to_vec(),
                ..set_row(row)
            };
            rows.push((row, before));
        }
        to = from;
    }
    rows.reverse();
    rows
}

/// Cut `text` at the blanks that its writer set between phrases, as in `光の中 影が`, but only where
/// the phrases have no room together and each has time enough. Scripts that set a blank after each
/// word tell nothing by it.
fn phrases(text: &[Timed], fit: Fit, end: f32) -> Vec<&[Timed]> {
    let wide = |t: &Timed| matches!(t.0, '々' | '\u{3041}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}');
    let mut out = Vec::new();
    let (mut from, mut last) = (0, None);
    let fits = |t: &[Timed]| break_rows(t, fit.row).len() <= fit.rows;
    for n in 1..text.len().saturating_sub(1) {
        let between = wide(&text[n - 1]) || wide(&text[n + 1]);
        if text[n].0 != ' ' || !between || break_cost(text, n) > 0 {
            continue;
        }
        if let Some(at) = last.filter(|_| !fits(&text[from..n])) {
            out.push(&text[from..at]);
            from = at;
            last = None;
        }
        if leaves_time(&text[from..], n - from, end) {
            last = Some(n);
        }
    }
    if let Some(at) = last.filter(|_| !fits(&text[from..])) {
        out.push(&text[from..at]);
        from = at;
    }
    out.push(&text[from..]);
    out
}

/// The rows of a line that is over at `end`, in the parts that are shown one after the other. What
/// is in brackets, such as a translation, does not share a part with the rest unless the whole line
/// fits in one.
fn parts(text: &[Timed], fit: Fit, end: f32) -> Vec<Vec<Row>> {
    /// Shorter than this, brackets are a part of what is sung.
    const ASIDE: i32 = 4 * EM;
    let whole = break_rows(text, fit.row);
    if whole.len() <= fit.rows {
        return vec![whole.into_iter().map(|(row, _)| row).collect()];
    }
    let mut cuts = vec![0];
    let mut open = None;
    let mut depth = 0;
    for (n, (c, ..)) in text.iter().enumerate() {
        if "(（".contains(*c) {
            open = open.or(Some(n));
            depth += 1;
        } else if ")）".contains(*c) && depth > 0 {
            depth -= 1;
            if depth == 0 {
                let from = open.take().unwrap_or(n);
                if width(&text[from..=n]) >= ASIDE {
                    cuts.extend([from, n + 1]);
                }
            }
        }
    }
    cuts.push(text.len());
    let pieces = cuts.windows(2).filter(|ends| ends[0] < ends[1]);
    let pieces: Vec<(&[Timed], f32)> = pieces
        .map(|ends| {
            let end = begins(&text[ends[1]..]).unwrap_or(end);
            (&text[ends[0]..ends[1]], end)
        })
        .collect();
    let by_phrase = pieces.iter().flat_map(|&(t, end)| phrases(t, fit, end));
    let by_phrase = share_out(by_phrase, fit);
    let as_written = share_out(pieces.iter().map(|&(t, _)| t), fit);
    if hurried(&by_phrase, end) > hurried(&as_written, end) {
        as_written
    } else {
        by_phrase
    }
}

/// How many of the parts of a line that is over at `end` have no time to be lit, so that words lose
/// theirs, and how many are a letter or two that are gone before they are read.
fn hurried(parts: &[Vec<Row>], end: f32) -> (usize, usize) {
    let sung = |part: &Vec<Row>| Some(part.first()?.letters.first()?.sung);
    let at: Vec<f32> = parts.iter().filter_map(sung).chain([end]).collect();
    let long: Vec<f32> = at.windows(2).map(|t| t[1] - t[0]).collect();
    let letters = |part: &Vec<Row>| part.iter().map(|r| r.letters.len()).sum::<usize>();
    let scraps = long
        .iter()
        .zip(parts)
        .filter(|(t, p)| **t < PART && letters(p) < 3);
    (long.iter().filter(|&&t| t < NONE).count(), scraps.count())
}

/// The rows of each piece, in parts that have room for them. No two pieces share one.
fn share_out<'a>(pieces: impl Iterator<Item = &'a [Timed]>, fit: Fit) -> Vec<Vec<Row>> {
    let mut out = Vec::new();
    for piece in pieces {
        let mut rows = break_rows(piece, fit.row);
        // The blank before a phrase is kept, for when the rows are set anew.
        if let Some((row, _)) = rows.first_mut() {
            let blanks = piece.iter().take_while(|t| t.0 == ' ');
            row.text.splice(..0, blanks.copied());
        }
        while !rows.is_empty() {
            // As few parts as there can be, and the next one begins where that reads best.
            let after = rows.len().div_ceil(fit.rows) - 1;
            let next = (1..=fit.rows.min(rows.len()))
                .filter(|&n| rows.len() - n <= after * fit.rows)
                .min_by_key(|&n| (rows.get(n).map_or(0, |r| r.1), fit.rows - n))
                .unwrap_or(rows.len());
            out.push(rows.drain(..next).map(|(row, _)| row).collect());
        }
    }
    out
}

fn set_row(text: &[Timed]) -> Row {
    let mut x = 0;
    let letters = text
        .iter()
        .map(|&(_, glyph, sung, _)| {
            let letter = Letter { x, glyph, sung };
            x += glyph.advance;
            letter
        })
        .collect();
    let text = text.to_vec();
    Row {
        letters,
        width: x,
        text,
    }
}

/// Whether words that all begin together leave `line` without times of their own.
fn is_whole(line: &LyricLine) -> bool {
    line.words.windows(2).all(|w| w[0].start == w[1].start)
}

/// The words of `line` that have a letter among those that are shown. Signs that the font lacks are
/// not, as in `timed`.
fn shown_words(line: &LyricLine) -> impl Iterator<Item = &LyricWord> {
    let is_drawn =
        |c: char| !c.is_whitespace() && !c.is_control() && glyph(c).is_some_and(|g| g.advance > 0);
    let mut left = LINE_LETTERS;
    line.words.iter().take(LINE_LETTERS).filter(move |word| {
        let shown = word.text.chars().take(left);
        let (letters, drawn) = shown.fold((0, false), |(letters, drawn), c| {
            (letters + 1, drawn || is_drawn(c))
        });
        left -= letters;
        drawn
    })
}

/// Seconds a font pixel takes at most in the lines that have no times of their words: a line
/// before a break is over long before the next one begins, which the others tell.
fn pace_of<'a>(lines: impl Iterator<Item = (&'a LyricLine, f32)>) -> f32 {
    /// Fewer lines say nothing about the others.
    const ENOUGH: usize = 5;
    /// Some lines are sung slower than most.
    const SLOWER: f32 = 1.3;
    let mut paces: Vec<f32> = lines
        .filter(|(line, end)| is_whole(line) && *end > line.start)
        .filter_map(|(line, end)| {
            let wide = width(&timed(line, end, f32::MAX)?);
            (wide > 0).then_some((end - line.start) / wide as f32)
        })
        .collect();
    if paces.len() < ENOUGH {
        return f32::MAX;
    }
    paces.sort_by(f32::total_cmp);
    paces[paces.len() / 2] * SLOWER
}

/// The characters of `line` that the font has, each with the time it is sung. None when the font
/// lacks too many of its letters to read the line; other signs, such as emoji, can be left out.
///
/// `pace` is how many seconds a font pixel takes at most, where only the line has a time.
fn timed(line: &LyricLine, end: f32, pace: f32) -> Option<Vec<Timed>> {
    let mut out: Vec<Timed> = Vec::new();
    let (mut had, mut lacked, mut left) = (0, 0, LINE_LETTERS);
    let whole = is_whole(line);
    // When the word before is over, if it says so.
    let mut over = None;
    for word in line.words.iter().take(LINE_LETTERS) {
        let first = out.len();
        for c in word.text.chars().take(left) {
            left -= 1;
            let c = if c.is_whitespace() { ' ' } else { c };
            if c.is_control() || c == ' ' && out.last().is_none_or(|l| l.0 == ' ') {
                continue;
            }
            match glyph(c) {
                // It would lie on the letter after it.
                Some(g) if g.advance == 0 => {}
                Some(g) => out.push((c, g, 0.0, None)),
                None => lacked += usize::from(c.is_alphabetic()),
            }
            had += 1;
        }
        let to = word.end.clamp(word.start, end.max(word.start));
        // A blank before the word is not sung.
        let first = first + out[first..].iter().take_while(|l| l.0 == ' ').count();
        sing_evenly(&mut out[first..], word.start, to);
        if let Some(letter) = out.get_mut(first).filter(|_| !whole) {
            letter.3 = Some((word.start - over.unwrap_or(word.start)).max(0.0));
        }
        if first < out.len() {
            over = Some(to).filter(|&to| to > word.start);
        }
    }
    if whole {
        // It is sung a little faster than its time allows.
        let long = (end - line.start - 0.3)
            .min(width(&out) as f32 * pace)
            .max(0.5)
            * 0.92;
        sing_evenly(&mut out, line.start, line.start + long);
    }
    let mut last = line.start;
    for (_, _, sung, _) in &mut out {
        last = sung.min(end).max(last);
        *sung = last;
    }
    (had > 0 && lacked * 4 <= had && !trim(&out).is_empty()).then_some(out)
}

/// The text of a line as it is compared with the others.
fn plain(line: &LyricLine) -> String {
    let words = line.words.iter().take(LINE_LETTERS);
    let words = words.flat_map(|w| w.text.chars());
    words
        .take(LINE_LETTERS)
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Put short lines that follow each other in one place, so that the eye need not jump each second.
fn pair_short(lines: Vec<Line>, fit: Fit) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for line in lines {
        match out.last_mut() {
            Some(last)
                if !last.towed
                    && !line.towed
                    && last.rows.len() + line.rows.len() <= fit.rows
                    && last.end - last.start < SHORT
                    && line.end - line.start < SHORT
                    && line.start - last.end < 0.1 =>
            {
                last.end = line.end;
                last.rest = line.rest;
                if let (Some(row), Some(blank)) = (last.rows.last_mut(), glyph(' ')) {
                    row.text.push((' ', blank, line.start, None));
                }
                last.rows.extend(line.rows);
            }
            _ => out.push(line),
        }
    }
    out
}

/// Sing the letters of `text` one after the other, a wide one for longer.
fn sing_evenly(text: &mut [Timed], from: f32, to: f32) {
    let total = width(text).max(1) as f32;
    let mut x = 0;
    for (_, g, sung, _) in text {
        *sung = from + (to - from) * x as f32 / total;
        x += g.advance;
    }
}

/// Cut a line that is sung for long, so that no piece is lit for longer than a line may be: where
/// the singer pauses, or else where it reads best. With each piece comes when it is over.
fn breaths(text: &[Timed], end: f32) -> Vec<(&[Timed], f32)> {
    /// A shorter wait than this is no pause.
    const PAUSE: f32 = 0.5;
    /// What may be a note that is held in a word is a pause only if it is longer than this.
    const HELD: f32 = 2.0;
    let text = trim(text);
    let (Some(first), Some(last)) = (text.first(), text.last()) else {
        return Vec::new();
    };
    let long = last.2 - first.2;
    if long <= LONGEST - 1.0 {
        return vec![(text, end)];
    }
    // From one letter to the next, most of the time.
    let mut gaps: Vec<f32> = text.windows(2).map(|t| t[1].2 - t[0].2).collect();
    gaps.sort_by(f32::total_cmp);
    let usual = gaps[gaps.len() / 2];
    let middle = (first.2 + last.2 + usual) / 2.0;
    let has_words = text.iter().any(|t| t.3.is_some());
    let worth = |n: usize| {
        let cost = break_cost(text, n);
        // Within a word of the song, its letters have no times.
        let between = !has_words || text[n].3.is_some() || cost <= -45;
        // Many files do not tell a pause from a held note: their words last until the next one.
        // Between phrases it does not matter which of them it is.
        let held = text[n].2 - text[n - 1].2 - usual;
        let least = if cost <= 20 { PAUSE } else { HELD };
        let held = if between && held >= least { held } else { 0.0 };
        let silent = text[n].3.filter(|&t| t >= PAUSE).unwrap_or(0.0);
        (
            [!cuts_word(text, n), between, leaves_time(text, n, end)],
            silent.max(held),
            [-45, 20].iter().filter(|&&most| cost <= most).count(),
            -(text[n].2 - middle).abs(),
        )
    };
    let cut = (1..text.len()).max_by(|&a, &b| {
        let (a, b) = (worth(a), worth(b));
        (a.0.cmp(&b.0))
            .then(a.1.total_cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.total_cmp(&b.3))
    });
    // A bad cut is worse than a piece that is lit for longer than it should be.
    let good = |&n: &usize| worth(n).0 == [true; 3];
    let Some(cut) = cut.filter(good) else {
        return vec![(text, end)];
    };
    let (before, after) = text.split_at(cut);
    let next = begins(after).unwrap_or(end);
    [breaths(before, next), breaths(after, end)].concat()
}

/// The parts of a line beside a street, each lit until the next one is sung.
fn lit(text: &[Timed], start: f32, end: f32, fit: Fit) -> Vec<Line> {
    let set = |pieces: Vec<(&[Timed], f32)>| -> Vec<Vec<Row>> {
        let parts = pieces.into_iter().flat_map(|(t, end)| parts(t, fit, end));
        parts.filter(|p| !p.is_empty()).collect()
    };
    let (mut parts, whole) = (set(breaths(text, end)), set(vec![(trim(text), end)]));
    if hurried(&whole, end).0 < hurried(&parts, end).0 {
        parts = whole;
    }
    let sung = |part: &Vec<Row>| Some(part.first()?.letters.first()?.sung);
    // When each part begins, and when the last one ends.
    let mut at: Vec<f32> = parts.iter().filter_map(sung).chain([end]).collect();
    let untimed: Vec<bool> = at.windows(2).map(|t| t[1] - t[0] < NONE).collect();
    let last_sung = |part: &Vec<Row>| Some(part.last()?.letters.last()?.sung);
    if untimed.first() == Some(&false) {
        // It comes a little early, but not so that it has to go before it is sung.
        let long = parts.first().and_then(last_sung).map_or(0.0, |t| t - at[0]);
        at[0] = start.max(at[0] - (LONGEST - NONE - long).clamp(0.0, 1.0));
    }
    // Parts without time take up to half of that of the part before them, and what they still lack
    // from the one after them.
    let mut n = 0;
    while n < parts.len() {
        let run = untimed[n..].iter().take_while(|&&u| u).count();
        if run == 0 {
            n += 1;
            continue;
        }
        let next = n + run;
        let needs = parts[n..next].iter().map(|part| {
            let letters: usize = part.iter().map(|r| r.letters.len()).sum();
            (0.12 * letters as f32).clamp(0.5, 3.0)
        });
        let needs: Vec<f32> = needs.collect();
        let need: f32 = needs.iter().sum();
        let earliest = if n == 0 {
            start
        } else {
            (at[n - 1] + at[n]) / 2.0
        };
        let latest = at.get(next + 1).map_or(end, |&t| (at[next] + t) / 2.0);
        let from = (at[next] - need).min(at[n]).max(earliest);
        let to = (from + need).max(at[next]).min(latest);
        at[next] = to;
        let mut begins = from;
        for (at, need_of_part) in at[n..next].iter_mut().zip(needs) {
            *at = begins;
            begins += (to - from) * need_of_part / need;
        }
        n = next;
    }
    // Where those beside them had little to give, the others make room as well.
    let least = NONE.min((end - start) / parts.len() as f32);
    for n in (0..parts.len()).rev() {
        at[n] = at[n].min(at[n + 1] - least);
    }
    at[0] = at[0].max(start);
    for n in 1..parts.len() {
        at[n] = at[n].max(at[n - 1] + least);
    }
    for ((part, t), untimed) in parts.iter_mut().zip(at.windows(2)).zip(untimed) {
        let total = part.iter().map(|r| r.width).sum::<i32>().max(1) as f32;
        let mut before = 0;
        for row in part {
            for letter in &mut row.letters {
                letter.sung = if untimed {
                    t[0] + (t[1] - t[0]) * 0.92 * (before + letter.x) as f32 / total
                } else {
                    letter.sung.min(t[1]).max(t[0])
                };
            }
            before += row.width;
            let blank = row.text.iter().take_while(|t| t.0 == ' ').count();
            // The blanks around the letters go with them.
            let (Some(first), Some(last)) = (row.letters.first(), row.letters.last()) else {
                continue;
            };
            for (n, from) in row.text.iter_mut().enumerate() {
                let letter = n
                    .checked_sub(blank)
                    .map_or(first, |n| row.letters.get(n).unwrap_or(last));
                from.2 = letter.sung;
            }
        }
    }
    // A word can be followed by a long silence, but letters that are sung evenly go on to the end.
    let evenly = text.iter().all(|t| t.3.is_none());
    let line = |(rows, t): (Vec<Row>, &[f32])| {
        let long = last_sung(&rows).map_or(0.0, |sung| sung - t[0]);
        let longest = if evenly {
            f32::MAX
        } else {
            LONGEST.max(long + PART)
        };
        Line {
            start: t[0],
            end: t[1].min(t[0] + longest),
            rest: None,
            rows,
            towed: false,
            site: None,
            sure: false,
        }
    };
    parts.into_iter().zip(at.windows(2)).map(line).collect()
}

/// Whether a word is cut in two, or a letter or two are on their own for a moment only. One that is
/// held can be on its own.
fn is_torn(parts: &[Line]) -> bool {
    let rows: Vec<&Row> = parts.iter().flat_map(|p| &p.rows).collect();
    let cut = |a: &Row, b: &Row| {
        let ends = a.text.last().zip(b.text.first());
        ends.is_some_and(|(&a, &b)| cuts_word(&[a, b], 1))
    };
    let letters = |p: &Line| p.rows.iter().map(|r| r.letters.len()).sum::<usize>();
    (parts.len() > 1
        && parts
            .iter()
            .any(|p| letters(p) < 3 && p.end - p.start < PART))
        || rows.windows(2).any(|r| cut(r[0], r[1]))
}

fn set_lines(song: &SongLyrics, fit: Fit) -> Vec<Line> {
    let known = |l: &&LyricLine| {
        let words = l.words.iter().take(LINE_LETTERS);
        let words = words.flat_map(|w| [w.start, w.end]);
        [l.start, l.end]
            .into_iter()
            .chain(words)
            .all(f32::is_finite)
    };
    let mut sung: Vec<&LyricLine> = song.lines.iter().take(SONG_LINES).filter(known).collect();
    // Lyrics without times come with all of them at zero.
    if sung.iter().all(|l| l.start <= 0.0 && l.end <= 0.0) {
        return Vec::new();
    }
    // Of lines that begin together (a line and its translation) only the first is shown.
    sung.sort_by(|a, b| a.start.total_cmp(&b.start));
    sung.dedup_by(|b, a| b.start - a.start < 0.05 && !plain(a).is_empty());
    let mut times: HashMap<String, u32> = HashMap::new();
    for line in &sung {
        *times.entry(plain(line)).or_default() += 1;
    }
    // A line without an end is over when the next one begins.
    let last_of = |n: usize, line: &LyricLine| {
        let next = sung.get(n + 1).map_or(f32::MAX, |l| l.start);
        let end = Some(line.end.min(next)).filter(|&end| end > line.start);
        end.unwrap_or(next)
    };
    // When the last word is over, if it says so. Many files have it go on until the next line, or
    // for ever.
    let held_until = |n: usize, line: &LyricLine| {
        let next = sung.get(n + 1).map_or(f32::MAX, |l| l.start);
        let last = shown_words(line).last().filter(|_| !is_whole(line))?;
        let says = last.end < next - 0.01 && last.end - last.start <= 2.0 * LONGEST;
        says.then_some(last.end)
    };
    // One with times of its own words is lit for as long as they are sung.
    let end_of = |n: usize, line: &LyricLine| {
        let words = shown_words(line).filter(|_| !is_whole(line));
        let starts = words.map(|w| w.start);
        let longest = starts.fold(line.start, f32::max) + LONGEST;
        last_of(n, line).min(held_until(n, line).map_or(longest, |t| longest.max(t)))
    };
    let pace = pace_of((sung.iter().enumerate()).map(|(n, &line)| (line, end_of(n, line))));
    let mut lines = Vec::new();
    let mut towed_until = f32::MIN;
    for (n, line) in sung.iter().enumerate() {
        let mut end = end_of(n, line);
        let Some(mut text) = timed(line, end, pace).filter(|_| end > line.start) else {
            continue;
        };
        let needs = width(&text) as f32 * pace;
        // A long line that is sung slowly takes more time than that, as the others tell.
        if is_whole(line) && pace < f32::MAX {
            let slow = line.start + (needs + REST).min(2.0 * LONGEST);
            let slow = slow.min(last_of(n, line));
            if slow > end {
                end = slow;
                text = timed(line, end, pace).unwrap_or(text);
            }
        }
        let start = line.start;
        let towed = times[&plain(line)] > 1
            && end - start <= LONGEST
            && width(trim(&text)) <= fit.towed
            && end - start >= SHORT
            && start >= towed_until + TOWED_EVERY;
        if towed {
            towed_until = end;
            let rows = vec![set_row(trim(&text))];
            lines.push(Line {
                start,
                end,
                rest: None,
                rows,
                towed,
                site: None,
                sure: false,
            });
            continue;
        }
        let mut parts = lit(&text, start, end, fit);
        if let (Some(last), Some(over)) = (parts.last_mut(), held_until(n, line)) {
            last.end = last.end.max(over.min(end));
        }
        lines.extend(parts);
        if let Some(last) = lines.last_mut() {
            let in_break = is_whole(line) && needs < end - start - 0.3;
            last.rest = in_break.then(|| start + needs.max(0.5) + REST);
        }
    }
    pair_short(lines, fit)
}

// ---- A place in the city ----

/// Which way a row runs from left to right.
#[derive(Clone, Copy, PartialEq)]
enum Run {
    /// Along the streets that fall to the right.
    Down,
    /// Along the streets that rise to the right.
    Up,
}

impl Run {
    /// The cell that is `along` cells along a row and `deep` rows of cells away from the viewer.
    fn cell(self, corner: (i32, i32), along: i32, deep: i32) -> (i32, i32) {
        match self {
            Self::Down => (corner.0 + along, corner.1 - 1 - deep),
            Self::Up => (corner.0 - 1 - deep, corner.1 - 1 - along),
        }
    }

    /// Art pixels of one font pixel along the row, and of one across it on the ground.
    fn ground(self) -> ([f32; 2], [f32; 2]) {
        let (x, y) = (4.0 / 3.0, 2.0 / 3.0);
        match self {
            Self::Down => ([x, -y], [x, y]),
            Self::Up => ([x, y], [-x, y]),
        }
    }
}

struct Site {
    /// The corner of the cells where the lowest row begins.
    corner: (i32, i32),
    run: Run,
    /// The cells under the letters.
    cells: Vec<(i32, i32)>,
    /// Whether a street runs under them.
    on_road: bool,
}

/// How much room the letters of a line take, in font pixels along their rows and up from the lowest.
#[derive(Clone, Copy)]
struct Extent {
    width: f32,
    height: f32,
    stands: bool,
}

impl Extent {
    fn of(line: &Line, style: LyricStyle) -> Self {
        let stands = style == LyricStyle::Standing;
        let above = line.rows.len().saturating_sub(1) as i32;
        Self {
            width: line.rows.iter().map(|r| r.width).max().unwrap_or(0) as f32,
            height: (above * if stands { STANDING_PITCH } else { EM } + EM) as f32,
            stands,
        }
    }

    /// The world pixels round the letters at `corner`: from the least to the most x, and y.
    fn at(self, run: Run, corner: (i32, i32)) -> [(f32, f32); 2] {
        let (along, across) = run.ground();
        let up = if self.stands {
            [0.0, STANDING_RISE]
        } else {
            across
        };
        let back = if self.stands { SET_BACK } else { 0.0 };
        let (x, y) = corner_at(corner);
        [(x, 0), (y, 1)].map(|(from, n)| {
            let from = from + across[n] * back;
            let (a, b) = (along[n] * self.width, up[n] * self.height);
            (
                from + a.min(0.0) + b.min(0.0),
                from + a.max(0.0) + b.max(0.0),
            )
        })
    }

    /// How far the letters at `corner` reach out of `x` and `y`: least in the middle when there is
    /// too little room.
    fn beyond(self, run: Run, corner: (i32, i32), x: (f32, f32), y: (f32, f32)) -> f32 {
        let past = |(from, to): (f32, f32), room: (f32, f32)| {
            let (before, after) = ((room.0 - from).max(0.0), (to - room.1).max(0.0));
            before + after + before.max(after)
        };
        let [across, high] = self.at(run, corner);
        past(across, x) + past(high, y)
    }
}

/// What a site must be like.
struct Want {
    around: (f32, f32),
    letters: Extent,
    /// Cells under lines that are still lit, those beside them, and those the letters hide or are
    /// hidden from.
    taken: HashSet<(i32, i32)>,
    /// Nothing may have been built over it by this time.
    from: f32,
    /// The world pixels on the screen for as long as the line is lit.
    x: (f32, f32),
    y: (f32, f32),
}

/// The world pixel of the corner of the cells that `(i, j)` names.
fn corner_at((i, j): (i32, i32)) -> (f32, f32) {
    (16.0 * (i - j) as f32, -8.0 * (i + j) as f32)
}

fn anchor_of(cell: &CellData) -> (i32, i32) {
    let (x, z) = cell.anchor_off;
    (cell.wx + i32::from(x), cell.wz + i32::from(z))
}

/// What would hide the ground of `cell`, of what is less than `reach` cells before it.
fn over(cell: (i32, i32), reach: i32, layout: &LayoutCache) -> impl Iterator<Item = &CellData> {
    (0..reach).filter_map(move |d| {
        let (x, z) = anchor_of(layout.get(cell.0 + d, cell.1 + d));
        let anchor = layout.get(x, z);
        (anchor.cat != CAT_NONE && i32::from(anchor.top) > (16 * d - 8).max(3)).then_some(anchor)
    })
}

/// The best site near `want.around` along a street. `lengths` are those of the rows of cells the
/// line covers, the closest to the viewer first.
///
/// First of all the letters are clear of other lines and whole in the picture. Then they keep off
/// roads and rails, and last they stay clear of buildings. Letters that stand rise over what is
/// behind them: they are on the near side of a block, where that is no street.
///
/// With it comes what is wrong with it, and whether that can be borne.
fn find_site(
    lengths: &[i32],
    want: &Want,
    timeline: &Timeline,
    layout: &LayoutCache,
) -> (Site, f32, bool) {
    #[derive(Clone, Copy)]
    struct Ground {
        road: bool,
        water: bool,
        built: bool,
        taken: bool,
    }
    let mut seen: HashMap<(i32, i32), Ground> = HashMap::new();
    let mut look = |cell: (i32, i32)| {
        *seen.entry(cell).or_insert_with(|| {
            let c = layout.get(cell.0, cell.1);
            Ground {
                road: c.kind == K_ROAD || c.arch == A_RAIL,
                water: c.kind == K_WATER,
                built: over(cell, 12, layout).any(|a| timeline.schedule_cell(a).0 < want.from),
                taken: want.taken.contains(&cell),
            }
        })
    };
    let inner = |(from, to): (f32, f32)| (from + EDGE, to - EDGE);
    let longest = lengths.iter().copied().max().unwrap_or(1);
    let deep = lengths.len() as i32;
    let cells = |run: Run, corner: (i32, i32)| {
        lengths
            .iter()
            .zip(0..)
            .flat_map(move |(&n, d)| (0..n).map(move |a| run.cell(corner, a, d)))
    };
    let mut best: Option<(f32, bool, Run, (i32, i32))> = None;
    for run in [Run::Down, Run::Up] {
        let (along, across) = run.ground();
        let (gx, gh) = ((longest * EM) as f32 * 0.5, (deep * EM) as f32 * 0.5);
        let middle = [0, 1].map(|n| along[n] * gx + across[n] * gh);
        let (x, y) = (want.around.0 - middle[0], want.around.1 - middle[1]);
        for sum in ((-y - 48.0) / 8.0).ceil() as i32..=((-y + 104.0) / 8.0).floor() as i32 {
            for diff in ((x - 200.0) / 16.0).ceil() as i32..=((x + 200.0) / 16.0).floor() as i32 {
                if (sum + diff) % 2 != 0 {
                    continue;
                }
                let corner = ((sum + diff) / 2, (sum - diff) / 2);
                let mut bad = [0.0f32; 4];
                let mut all = 0.0f32;
                for cell in cells(run, corner) {
                    let g = look(cell);
                    let found = [g.road, g.built, g.taken, g.water];
                    for (n, is) in bad.iter_mut().zip(found) {
                        *n += f32::from(u8::from(is));
                    }
                    all += 1.0;
                }
                // How much of the row is right beside a street.
                let beside = |d: i32| {
                    let roads = (0..longest).filter(|&a| {
                        let c = run.cell(corner, a, d);
                        layout.get(c.0, c.1).kind == K_ROAD
                    });
                    roads.count() as f32 / longest as f32
                };
                let (kerb, behind) = if want.letters.stands {
                    (beside(-1), beside(deep) + beside(deep + 1))
                } else {
                    (beside(-1).max(beside(deep)), 0.0)
                };
                let some = |n: f32, least: f32, whole: f32| {
                    if n > 0.0 {
                        least + whole * n / all
                    } else {
                        0.0
                    }
                };
                let (cx, cy) = corner_at(corner);
                let cut = want.letters.beyond(run, corner, want.x, want.y);
                let near = want
                    .letters
                    .beyond(run, corner, inner(want.x), inner(want.y));
                let good = bad[0] == 0.0 && bad[2] == 0.0 && cut == 0.0;
                let cost = some(bad[0], 5000.0, 4000.0)
                    + some(bad[1], 200.0, 1400.0)
                    + some(bad[2], 16000.0, 4000.0)
                    + some(bad[3], 0.0, 60.0)
                    + if cut > 0.0 { CUT + 1000.0 * cut } else { 0.0 }
                    + 60.0 * near
                    + 1100.0 * (1.0 - kerb)
                    + 1500.0 * behind
                    + (cx - x).abs() * 0.5
                    + (cy - y).abs();
                // What can be borne comes before all that cannot.
                if best.is_none_or(|b| good && !b.1 || good == b.1 && cost < b.0) {
                    best = Some((cost, good, run, corner));
                }
            }
        }
    }
    let (cost, good, run, corner) = best.unwrap_or((f32::MAX, false, Run::Down, (0, 0)));
    let cells: Vec<_> = cells(run, corner).collect();
    let site = Site {
        corner,
        run,
        on_road: cells.iter().any(|&c| look(c).road),
        cells,
    };
    (site, cost, good)
}

// ---- Drawing ----

/// One pixel of a banner, in world pixels, over everything else.
pub struct Stamp {
    pub x: i32,
    pub y: i32,
    pub col: i32,
}

/// The art under the letters.
pub struct Below<'a> {
    /// World pixel at the bottom left of the art.
    pub origin: (i32, i32),
    /// Whether a building or a tree stands at an art pixel, counted from there.
    pub built: &'a dyn Fn(i32, i32) -> bool,
    pub night: f32,
}

/// A line in font space, which the post pass lays into the picture: premultiplied RGBA8, the
/// lowest row first.
pub struct Tile {
    /// Where font pixel (0, 0) is in the art, in art pixels.
    at: [f32; 2],
    /// Font pixels per art pixel: `gx = m[0] * x + m[1] * y`, `gh = m[2] * x + m[3] * y`.
    into: [f32; 4],
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

/// How lit a font pixel is.
#[derive(Clone, Copy, Default)]
struct Light {
    rgb: [f32; 3],
    /// How much of the letter is there.
    solid: f32,
}

/// Lyrics of one song in the city.
pub struct CityLyrics {
    song: Arc<SongLyrics>,
    fit: Fit,
    lines: Vec<Line>,
    /// When the building with this anchor may land.
    holds: HashMap<(i32, i32), f32>,
    pub stamps: Vec<Stamp>,
    /// World pixels in the shadow of a banner.
    pub shadow: Vec<(i32, i32)>,
}

/// Let each of `waiting` land no sooner than at its time.
fn defer(holds: &mut HashMap<(i32, i32), f32>, waiting: Vec<((i32, i32), f32)>) {
    for (anchor, later) in waiting {
        let hold = holds.entry(anchor).or_insert(later);
        *hold = hold.max(later);
    }
}

/// Where the camera is at a time, and the size of the picture.
pub struct View<X: Fn(f32) -> f32> {
    pub cam_x: X,
    /// Where the camera is now: after a jump ahead it is behind the build front for a while.
    pub cam_y: f32,
    pub art: (usize, usize),
    /// How much of the art is on the screen, from its left and its bottom.
    pub seen: (f32, f32),
}

impl<X: Fn(f32) -> f32> View<X> {
    /// Where the camera will be at `t`, as it follows the build front from where it is `now`.
    fn cam_y_at(&self, t: f32, now: f32, timeline: &Timeline) -> f32 {
        let front = |t: f32| 8.0 * timeline.q_ahead(t);
        let late = front(now) - self.cam_y;
        front(t) - late * (-CAMERA_PACE * (t - now).max(0.0)).exp()
    }
}

impl CityLyrics {
    /// The lyrics of `song` for a picture of that many art pixels across and up.
    pub fn new(song: Arc<SongLyrics>, seen: (usize, usize)) -> Self {
        let fit = Fit::of(seen);
        Self {
            lines: set_lines(&song, fit),
            song,
            fit,
            holds: HashMap::new(),
            stamps: Vec::new(),
            shadow: Vec::new(),
        }
    }

    /// When each line that has a place begins, and the cells under it.
    #[cfg(test)]
    pub fn places(&self) -> impl Iterator<Item = (f32, &[(i32, i32)])> {
        (self.lines.iter()).filter_map(|l| Some((l.start, l.site.as_ref()?.cells.as_slice())))
    }

    /// When each line that is sung at `now` begins, and the world pixels round each of its letters:
    /// the least and the most x, the least and the most y.
    #[cfg(test)]
    pub fn letters(&self, now: f32) -> Vec<(f32, [f32; 4])> {
        let stands = self.song.style == LyricStyle::Standing;
        let sung = |l: &&Line| (l.start..l.end).contains(&now);
        let mut found = Vec::new();
        for line in self.lines.iter().filter(sung) {
            let Some(site) = &line.site else { continue };
            let (along, across) = site.run.ground();
            let (up, pitch) = if stands {
                ([0.0, STANDING_RISE], STANDING_PITCH)
            } else {
                (across, EM)
            };
            let back = if stands { SET_BACK } else { 0.0 };
            let (x, y) = corner_at(site.corner);
            let (x, y) = (x + across[0] * back, y + across[1] * back);
            for (row, above) in line.rows.iter().rev().zip(0..) {
                for letter in &row.letters {
                    let at = |gx: i32, gh: i32| {
                        let (gx, gh) = ((letter.x + gx) as f32, (above * pitch + gh) as f32);
                        let [x, y] =
                            [(x, 0), (y, 1)].map(|(from, n)| from + along[n] * gx + up[n] * gh);
                        (x, y)
                    };
                    let g = letter.glyph;
                    let (right, top) = (g.left + g.width, g.low + g.height);
                    let ends = [(g.left, g.low), (right, g.low), (g.left, top), (right, top)];
                    let ends = ends.map(|(gx, gh)| at(gx, gh));
                    let least = ends
                        .iter()
                        .fold((f32::MAX, f32::MAX), |a, b| (a.0.min(b.0), a.1.min(b.1)));
                    let most = ends
                        .iter()
                        .fold((f32::MIN, f32::MIN), |a, b| (a.0.max(b.0), a.1.max(b.1)));
                    found.push((line.start, [least.0, most.0, least.1, most.1]));
                }
            }
        }
        found
    }

    /// Whether these are the lyrics of `song`, set for a picture of that many art pixels.
    pub fn is_of(&self, song: &Arc<SongLyrics>, seen: (usize, usize)) -> bool {
        Arc::ptr_eq(&self.song, song) && self.fit == Fit::of(seen)
    }

    /// Whether there is a line to show.
    pub fn has_lines(&self) -> bool {
        !self.lines.is_empty()
    }

    /// The build front jumped. The line that is lit keeps its place if the song goes on; after a
    /// seek that place may be far off.
    pub fn replan(&mut self, now: f32, goes_on: bool, timeline: &Timeline, layout: &LayoutCache) {
        // What is on its way down lands when it was to.
        let mut held = self.holds.clone();
        held.retain(|_, &mut t| goes_on && (now..now + LANDS).contains(&t));
        for n in 0..self.lines.len() {
            let line = &mut self.lines[n];
            if !goes_on || now < line.start - 1.2 || now > line.end + 1.2 {
                line.site = None;
                line.sure = false;
            }
            defer(&mut held, self.waiting(n, now, timeline, layout));
        }
        self.holds = held;
    }

    /// What would be built over line `n`, and when it may land: bit by bit when the line is over.
    /// What stands there already, or is about to land, stays.
    fn waiting(
        &self,
        n: usize,
        now: f32,
        timeline: &Timeline,
        layout: &LayoutCache,
    ) -> Vec<((i32, i32), f32)> {
        let line = &self.lines[n];
        // All that waited for a line lands within this time after it.
        let site = line.site.iter().filter(|_| line.end + 1.5 > now);
        let cells = site.flat_map(|site| &site.cells);
        cells
            .flat_map(|&c| over(c, 5, layout))
            .filter(|a| self.held(a, timeline.schedule_cell(a).0) >= now + LANDS)
            .map(|a| (anchor_of(a), line.end + 0.3 + (a.seed % 16) as f32 * 0.07))
            .collect()
    }

    /// Take the site from line `n`. What waited for it alone lands soon, one after the other.
    fn leave(&mut self, n: usize, now: f32, timeline: &Timeline, layout: &LayoutCache) {
        for (anchor, later) in self.waiting(n, now, timeline, layout) {
            let soon = now + LANDS + later - self.lines[n].end;
            self.holds.insert(anchor, soon);
        }
        self.lines[n].site = None;
        for other in 0..self.lines.len() {
            let waiting = self.waiting(other, now, timeline, layout);
            defer(&mut self.holds, waiting);
        }
    }

    /// The world pixels that are in the picture for as long as `line` is lit, `margin` from its
    /// edges and over what is played.
    fn room(
        &self,
        line: &Line,
        now: f32,
        timeline: &Timeline,
        view: &View<impl Fn(f32) -> f32>,
        margin: f32,
    ) -> ((f32, f32), (f32, f32)) {
        let (on, off) = ((line.start - 0.6).max(now).min(line.end), line.end);
        let [x_on, x_off] = [on, off].map(&view.cam_x);
        let [y_on, y_off] = [on, off].map(|t| view.cam_y_at(t, now, timeline));
        let left = |cam: f32| cam - view.art.0 as f32 * 0.5;
        let bottom = |cam: f32| cam - view.art.1 as f32 * 0.5;
        (
            (
                left(x_on.max(x_off)) + margin,
                left(x_on.min(x_off)) + view.seen.0 - margin,
            ),
            (
                bottom(y_off) + view.seen.1 * 0.12 + margin,
                bottom(y_on) + view.seen.1 * 0.97 - margin,
            ),
        )
    }

    /// The best site for `line` as the `n`th, what is wrong with it, and whether that can be borne.
    fn site_for(
        &self,
        n: usize,
        line: &Line,
        now: f32,
        timeline: &Timeline,
        layout: &LayoutCache,
        view: &View<impl Fn(f32) -> f32>,
    ) -> (Site, f32, bool) {
        let mid = (line.start * 0.45 + line.end * 0.55).max(now);
        // Not every line in the middle.
        let side = if n.is_multiple_of(2) { 26.0 } else { -26.0 };
        let cam_x = &view.cam_x;
        let (art_w, art_h) = (view.art.0 as f32, view.art.1 as f32);
        let (x, y) = self.room(line, now, timeline, view, 4.0);
        // Two rows of standing letters hide the ground of two cells behind them.
        let rise = match self.song.style {
            LyricStyle::Projected => 1,
            LyricStyle::Standing => MAX_ROWS as i32,
        };
        let near = self.lines[n.saturating_sub(6)..].iter().take(12);
        let taken = near
            .filter(|l| l.end + 1.2 > line.start - 1.2 && l.start - 1.2 < line.end + 1.2)
            .filter_map(|l| l.site.as_ref())
            .flat_map(|s| s.cells.iter())
            .flat_map(|c| BESIDE.map(|d| (c.0 + d.0, c.1 + d.1)))
            .flat_map(|c| (-rise..=rise).map(move |d| (c.0 + d, c.1 + d)))
            .collect();
        let want = Want {
            letters: Extent::of(line, self.song.style),
            around: (
                cam_x(mid) + (view.seen.0 - art_w) * 0.5 + side,
                view.cam_y_at(mid, now, timeline) - art_h * 0.5 + view.seen.1 * 0.675,
            ),
            taken,
            from: now + LANDS,
            x,
            y,
        };
        let cells = |r: &Row| ((r.width - 1).max(1) as u32).div_ceil(EM as u32) as i32;
        let lengths: Vec<i32> = match self.song.style {
            LyricStyle::Projected => line.rows.iter().rev().map(cells).collect(),
            LyricStyle::Standing => vec![line.rows.iter().map(cells).max().unwrap_or(1)],
        };
        find_site(&lengths, &want, timeline, layout)
    }

    /// Give the next line that comes soon a site. One a frame: a site takes some looking.
    pub fn place(
        &mut self,
        now: f32,
        timeline: &Timeline,
        layout: &LayoutCache,
        view: &View<impl Fn(f32) -> f32>,
    ) {
        // Until a line is seen it can still go elsewhere.
        for n in 0..self.lines.len() {
            let line = &self.lines[n];
            let left = line.start - now;
            if line.sure || left > AGAIN || line.site.is_none() {
                continue;
            }
            let (x, y) = self.room(line, now, timeline, view, 0.0);
            let letters = Extent::of(line, self.song.style);
            let out =
                (line.site.as_ref()).is_some_and(|s| letters.beyond(s.run, s.corner, x, y) > 0.0);
            self.lines[n].sure = true;
            if out && !self.lines[n].is_lit(now) {
                self.leave(n, now, timeline, layout);
            }
        }
        let next = self
            .lines
            .iter()
            .position(|l| !l.towed && l.site.is_none() && l.end > now && l.start - now <= AHEAD);
        let Some(n) = next else { return };
        let line = &self.lines[n];
        let (site, cost, good) = self.site_for(n, line, now, timeline, layout, view);
        let mut best = (cost, site, None);
        // What has no room at once comes bit by bit.
        if !good {
            let shape = |l: &Line| {
                let widths: Vec<_> = l.rows.iter().map(|r| r.width).collect();
                (widths, l.start, l.end)
            };
            let mut tried = shape(line);
            let text: Vec<Timed> = line.rows.iter().flat_map(|r| &r.text).copied().collect();
            let rest = line.rest;
            let early = rest.filter(|&t| line.start < t && t < line.end);
            let early = early.map(|t| (self.fit, t));
            let bit_by_bit = self.fit.shorter().map(|fit| (fit, line.end));
            for (fit, end) in bit_by_bit.chain(early) {
                let tiny = fit.row < ROW_CELLS.0 * EM;
                if (tiny || end < line.end) && best.0 < CUT {
                    break;
                }
                let mut parts = lit(&text, line.start, end, fit);
                // One or two letters can be read while they come and go.
                let least = if tiny { 0.0 } else { PART };
                if let Some(last) = parts.last_mut() {
                    last.rest = rest;
                    last.end = end;
                }
                if parts.len() > 1 && parts.iter().any(|p| p.end - p.start < least) {
                    continue;
                }
                // After a seek the first of them may be over.
                let Some(at) = parts.iter().position(|p| p.end > now) else {
                    continue;
                };
                // Scraps are harder to read than a whole line that lies badly.
                let torn = is_torn(&parts[at..]);
                if best.0 < CUT && torn {
                    continue;
                }
                let this = shape(&parts[at]);
                if this == tried {
                    continue;
                }
                tried = this;
                let (site, cost, good) = self.site_for(n, &parts[at], now, timeline, layout, view);
                let (cost, good) = if torn {
                    (cost + TORN, false)
                } else {
                    (cost, good)
                };
                if good || cost < best.0 {
                    best = (cost, site, Some((at, parts)));
                }
                if good {
                    break;
                }
            }
        }
        let (_, site, parts) = best;
        let n = if let Some((at, parts)) = parts {
            self.lines.splice(n..=n, parts);
            n + at
        } else {
            n
        };
        self.lines[n].site = Some(site);
        self.lines[n].sure = self.lines[n].start - now <= AGAIN;
        let waiting = self.waiting(n, now, timeline, layout);
        defer(&mut self.holds, waiting);
    }

    /// When `cell` is built, if it would be at `t` without the lyrics.
    pub fn held(&self, cell: &CellData, t: f32) -> f32 {
        if self.holds.is_empty() {
            return t;
        }
        self.holds
            .get(&anchor_of(cell))
            .map_or(t, |&hold| t.max(hold))
    }

    /// Draw the planes into `sky`, with their banners, for a picture of `art` pixels round `cam`.
    pub fn tow(
        &mut self,
        now: f32,
        wall: f32,
        cam: (f32, f32),
        art: (f32, f32),
        night: f32,
        sky: &mut Vec<SkyObj>,
    ) {
        self.stamps.clear();
        self.shadow.clear();
        for line in self.lines.iter().filter(|l| l.towed) {
            tow(
                line,
                now,
                wall,
                cam,
                art,
                night,
                sky,
                &mut self.stamps,
                &mut self.shadow,
            );
        }
    }

    /// The lines that are lit, the latest last. Of too many, those that are sung come first.
    pub fn tiles(&self, now: f32, below: &Below<'_>) -> Vec<Tile> {
        let mut lit: Vec<(f32, usize)> = (self.lines.iter().enumerate())
            .filter(|(_, l)| l.site.is_some() && l.is_lit(now))
            .map(|(n, l)| ((l.start - now).max(now - l.end).max(0.0), n))
            .collect();
        lit.sort_by(|a, b| a.0.total_cmp(&b.0));
        lit.truncate(MAX_TILES);
        lit.sort_by_key(|l| l.1);
        lit.iter()
            .filter_map(|&(_, n)| tile(&self.lines[n], n, self.song.style, now, below))
            .collect()
    }
}

/// Font pixels of one letter's fall and sinking, and how much of it is there.
fn standing(line: &Line, quick: f32, nth: usize, now: f32) -> (f32, f32) {
    let age = now - (line.start - (0.95 - 0.04 * nth.min(16) as f32) * quick);
    let gone = ((now - line.end - 0.2 * quick) / (0.7 * quick)).clamp(0.0, 1.0);
    let fall = if age < 0.0 {
        let t = (1.0 + age / 0.3).max(0.0);
        MARGIN as f32 * (1.0 - t * t)
    } else {
        2.0 * (-age * 7.0).exp() * (age * 17.0).sin().max(0.0)
    };
    let tall = (STANDING_PITCH * MAX_ROWS as i32) as f32;
    (fall - gone * gone * tall, (1.0 + age / 0.3).clamp(0.0, 1.0))
}

fn tile(line: &Line, n: usize, style: LyricStyle, now: f32, below: &Below<'_>) -> Option<Tile> {
    let site = line.site.as_ref()?;
    if !line.is_lit(now) {
        return None;
    }
    let quick = line.quick();
    let gone = line.gone(now);
    let dark = below.night > 0.4;
    let stands = style == LyricStyle::Standing;
    let tint: [f32; 3] = if stands && !dark {
        [
            [1.0, 0.5, 0.15],
            [0.1, 0.78, 1.0],
            [1.0, 0.42, 0.7],
            [0.45, 0.92, 0.3],
        ][n % 4]
    } else if !dark {
        [
            [1.0, 0.76, 0.3],
            [0.35, 0.85, 1.0],
            [1.0, 0.52, 0.8],
            [0.56, 0.96, 0.4],
        ][n % 4]
    } else {
        [
            [1.0, 0.86, 0.6],
            [0.5, 0.93, 1.0],
            [1.0, 0.62, 0.86],
            [0.78, 1.0, 0.7],
        ][n % 4]
    };

    // The letters, one value per font pixel.
    let pitch = if stands { STANDING_PITCH } else { EM };
    let widest = line.rows.iter().map(|r| r.width).max().unwrap_or(0);
    let (w, h) = (
        widest + 2 * MARGIN,
        pitch * line.rows.len() as i32 + 2 * MARGIN,
    );
    let mut lights = vec![Light::default(); (w * h) as usize];
    let total: i32 = line.rows.iter().map(|r| r.width).sum();
    let (mut done, mut nth) = (0, 0);
    for (r, row) in line.rows.iter().enumerate() {
        let base = pitch * (line.rows.len() - 1 - r) as i32;
        for l in &row.letters {
            nth += 1;
            let sung = ((now - l.sung) / 0.12).clamp(0.0, 1.0);
            let flash = (1.0 - (now - l.sung) / 0.4).clamp(0.0, 1.0) * sung;
            let (lift, solid) = if stands {
                standing(line, quick, nth, now)
            } else {
                // The projector sweeps the line in before it is sung.
                let u = (done + l.x) as f32 / total.max(1) as f32;
                let shown = (now - (line.start - (1.1 - 0.6 * u) * quick)) / 0.35;
                (0.0, shown.clamp(0.0, 1.0) * (1.0 - gone))
            };
            if solid <= 0.01 {
                continue;
            }
            let plain = match (stands, dark) {
                (true, true) => [0.5, 0.54, 0.68],
                (true, false) => [0.97, 0.96, 0.93],
                (false, true) => [0.85; 3],
                // Pale enough for a street, and not as white as snow.
                (false, false) => [0.72, 0.79, 0.94],
            };
            // Standing letters are lit from within when they are sung.
            let lit = tint.map(|c| if stands && dark { c * 0.8 + 0.2 } else { c } + 0.35 * flash);
            let there = if stands { 1.0 } else { solid };
            let rgb = [0, 1, 2].map(|c| (plain[c] + (lit[c] - plain[c]) * sung) * there);
            for (gx, gh) in l.glyph.pixels() {
                let (x, y) = (l.x + gx, base + gh + lift.round() as i32);
                // What has sunk below the ground is gone.
                if stands && y < 0 {
                    continue;
                }
                let (x, y) = (x + MARGIN, y + MARGIN);
                if (0..w).contains(&x) && (0..h).contains(&y) {
                    lights[(y * w + x) as usize] = Light { rgb, solid };
                }
            }
        }
        done += row.width;
    }

    let (along, across) = site.run.ground();
    let up = if stands { [0.0, STANDING_RISE] } else { across };
    // Standing letters are a little behind the edge of the pavement.
    let set_back = if stands { SET_BACK } else { 0.0 };
    let (x, y) = corner_at(site.corner);
    let corner = (x as i32 - below.origin.0, y as i32 - below.origin.1);
    let from = [across[0] * set_back, across[1] * set_back];
    let at = [corner.0 as f32 + from[0], corner.1 as f32 + from[1]];
    let det = along[0] * up[1] - along[1] * up[0];
    let into = [up[1] / det, -up[0] / det, -along[1] / det, along[0] / det];

    // By day projected letters have their shadow alone.
    let glows = stands || dark;
    let glow = glows.then(|| blur(&lights, w, h));
    let around = glows.then(|| {
        let shapes: Vec<Light> = (lights.iter())
            .map(|l| Light {
                rgb: [l.solid; 3],
                solid: l.solid,
            })
            .collect();
        blur(&shapes, w, h)
    });
    let light = |x: i32, y: i32| {
        if (0..w).contains(&x) && (0..h).contains(&y) {
            lights[(y * w + x) as usize]
        } else {
            Light::default()
        }
    };
    let (tw, th) = (w as usize * FINE, h as usize * FINE);
    let mut rgba = Vec::with_capacity(tw * th * 4);
    for ty in 0..th {
        for tx in 0..tw {
            let (fx, fy) = (
                (tx as f32 + 0.5) / FINE as f32,
                (ty as f32 + 0.5) / FINE as f32,
            );
            let halo = (glow.as_ref()).map_or([0.0; 3], |g| between(g, w, h, fx - 0.5, fy - 0.5));
            let l = light(fx as i32, fy as i32);
            // How solid the letters are that many steps away in the art.
            let behind = |step: [f32; 2], steps: f32| {
                let (dx, dy) = (step[0] * steps, step[1] * steps);
                let (gx, gy) = (
                    fx - into[0] * dx - into[1] * dy,
                    fy - into[2] * dx - into[3] * dy,
                );
                light(gx.floor() as i32, gy.floor() as i32).solid
            };
            // Behind a standing letter is its side, away from the viewer.
            let side = stands
                && l.solid < 0.01
                && [0.6, 1.2, 1.8].iter().any(|&k| behind(across, k) > 0.5);
            let cast = if glows {
                0.0
            } else {
                behind(SHADOW_STEP, 1.0).max(behind(SHADOW_STEP, 2.0))
            };
            if l.solid.max(cast) < 0.01 && !side && halo.iter().all(|&c| c < 0.004) {
                rgba.extend([0; 4]);
                continue;
            }
            let (gx, gh) = (fx - MARGIN as f32, fy - MARGIN as f32);
            // Rounded apart from the corner, or it would change as the camera moves.
            let ax = corner.0 + (from[0] + along[0] * gx + up[0] * gh).floor() as i32;
            let ay = corner.1 + (from[1] + along[1] * gx + up[1] * gh).floor() as i32;
            // Lit windows, bright walls and the traffic would run into the strokes.
            let most = match (stands, dark) {
                (false, false) => 0.0,
                _ if !(stands && site.on_road || (below.built)(ax, ay)) => 0.0,
                (false, true) => DUSK,
                (true, false) => COVERED * 0.6,
                (true, true) => COVERED,
            };
            let aura = match &around {
                Some(around) if most > 0.0 => {
                    most * (between(around, w, h, fx - 0.5, fy - 0.5)[0] * 3.0).min(1.0)
                }
                _ => 0.0,
            };
            let texel = if stands {
                let glare = if dark { 0.55 } else { 0.0 };
                if l.solid >= 0.01 {
                    [
                        l.rgb[0] * l.solid,
                        l.rgb[1] * l.solid,
                        l.rgb[2] * l.solid,
                        l.solid,
                    ]
                } else if side {
                    let shade = if dark {
                        [0.05, 0.05, 0.1]
                    } else {
                        [0.2, 0.18, 0.26]
                    };
                    [
                        shade[0] + halo[0] * 0.2,
                        shade[1] + halo[1] * 0.2,
                        shade[2] + halo[2] * 0.2,
                        1.0,
                    ]
                } else {
                    let glare = glare * (1.0 - 0.6 * aura);
                    [halo[0] * glare, halo[1] * glare, halo[2] * glare, aura]
                }
            } else {
                // The strokes hide the ground, or its pattern would show in them.
                let free = 1.0 - l.solid;
                let (under, tint, glare) = if dark {
                    (aura * free, [0.0; 3], 0.4 * free)
                } else {
                    (SHADOW * cast * free, SHADOW_TINT, 0.0)
                };
                let c = [0, 1, 2].map(|c| l.rgb[c] + halo[c] * glare + tint[c] * under);
                [c[0], c[1], c[2], l.solid + under]
            };
            rgba.extend(texel.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
        }
    }
    Some(Tile {
        at,
        into,
        width: tw,
        height: th,
        rgba,
    })
}

/// The light around the letters.
fn blur(lights: &[Light], w: i32, h: i32) -> Vec<[f32; 3]> {
    let part = |d: i32| (1.0 - d.abs() as f32 / (GLOW + 1) as f32) / (GLOW + 1) as f32;
    let mut across = vec![[0.0f32; 3]; lights.len()];
    for (at, l) in lights.iter().enumerate().filter(|(_, l)| l.solid > 0.0) {
        let (x, y) = (at as i32 % w, at as i32 / w);
        for n in (x - GLOW).max(0)..=(x + GLOW).min(w - 1) {
            let there = &mut across[(y * w + n) as usize];
            for (sum, light) in there.iter_mut().zip(l.rgb) {
                *sum += light * l.solid * part(n - x);
            }
        }
    }
    let mut out = vec![[0.0f32; 3]; lights.len()];
    for y in 0..h {
        for n in (y - GLOW).max(0)..=(y + GLOW).min(h - 1) {
            for x in 0..w {
                let from = across[(n * w + x) as usize];
                for (sum, light) in out[(y * w + x) as usize].iter_mut().zip(from) {
                    *sum += light * part(n - y);
                }
            }
        }
    }
    out
}

/// The value at `(x, y)` between the four around it.
fn between(from: &[[f32; 3]], w: i32, h: i32, x: f32, y: f32) -> [f32; 3] {
    let (x0, y0) = (x.floor(), y.floor());
    let (u, v) = (x - x0, y - y0);
    let at = |dx: i32, dy: i32| {
        let (x, y) = (
            (x0 as i32 + dx).clamp(0, w - 1),
            (y0 as i32 + dy).clamp(0, h - 1),
        );
        from[(y * w + x) as usize]
    };
    let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
    [0, 1, 2].map(|n| (a[n] * (1.0 - u) + b[n] * u) * (1.0 - v) + (c[n] * (1.0 - u) + d[n] * u) * v)
}

/// Put `tiles` under the art in the same texture, so that they are always of the same frame, and
/// tell the post pass about them in `state` (see `pixel_surface_post.frag`).
pub fn attach(art: CpuSurface, tiles: &[Tile], state: &mut Vec<f32>) -> CpuSurface {
    if tiles.is_empty() {
        return art;
    }
    let width = tiles
        .iter()
        .map(|t| t.width)
        .fold(art.width as usize, usize::max);
    let height = art.height as usize + tiles.iter().map(|t| t.height).sum::<usize>();
    let sizes = [width as f32, height as f32, FINE as f32, MARGIN as f32];
    state.push(tiles.len() as f32);
    state.extend(sizes);
    let art_height = art.height as usize;
    let as_wide = art.width as usize == width;
    let (mut rgba, narrow) = if as_wide {
        (art.rgba, None)
    } else {
        (Vec::new(), Some((art.rgba, art.width as usize)))
    };
    rgba.reserve(width * height * 4 - rgba.len());
    let mut put = |bytes: &[u8], w: usize| {
        for row in bytes.chunks_exact(w * 4) {
            rgba.extend_from_slice(row);
            rgba.resize(rgba.len() + (width - w) * 4, 0);
        }
    };
    if let Some((bytes, w)) = &narrow {
        put(bytes, *w);
    }
    let mut row = art_height;
    for t in tiles {
        state.extend([t.at[0], t.at[1], t.width as f32, t.height as f32]);
        state.extend(t.into);
        state.extend([row as f32, 0.0, 0.0, 0.0]);
        put(&t.rgba, t.width);
        row += t.height;
    }
    CpuSurface {
        width: width as u32,
        height: height as u32,
        rgba,
    }
}

/// What tows a line, by how fast the line lets it fly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Craft {
    Liner,
    Propeller,
    Airship,
}

impl Craft {
    fn kind(self) -> SkyKind {
        match self {
            Self::Liner => SkyKind::Liner,
            Self::Propeller => SkyKind::Propeller,
            Self::Airship => SkyKind::Airship,
        }
    }

    /// Art pixels a second to the left with nothing to wait for.
    fn cruise(self) -> f32 {
        match self {
            Self::Liner => 74.0,
            Self::Propeller => 54.0,
            Self::Airship => 38.0,
        }
    }

    /// Art pixels to the left from the end of the craft to its middle.
    fn tail(self) -> i32 {
        match self {
            Self::Liner => 12,
            Self::Propeller => 10,
            Self::Airship => 20,
        }
    }
}

/// How a line is towed: slowly enough that the whole banner is in the picture from the first word
/// to the last, and at the speed of the craft before and after.
struct Flight {
    craft: Craft,
    /// Half the time the line is sung.
    half: f32,
    /// Art pixels a second to the left while it is sung.
    speed: f32,
    /// Seconds from the line in which the banner is out of the picture.
    away: f32,
    /// How far above the middle of the picture the banner is halfway through the line.
    above: f32,
}

impl Flight {
    /// The least speed: it never stops in the air.
    const SLOW: f32 = 12.0;
    /// Seconds it takes to change speed.
    const EASE: f32 = 1.0;
    /// Rope between the craft and the banner.
    const ROPE: i32 = 14;

    /// For a banner `w` by `h` in a picture of `art` pixels. The craft climbs a pixel for every two
    /// it flies, and so does the banner from its end to its beginning.
    fn new(length: f32, (w, h): (i32, i32), art: (f32, f32)) -> Self {
        const EDGE: f32 = 6.0;
        let (w, h) = (w as f32, h as f32);
        let half = length * 0.5;
        let aside = art.0 * 0.5 - EDGE - w * 0.5;
        let room = (art.1 * 0.5 - EDGE - w * 0.25 - h * 0.5).max(0.0);
        let above = (room * 0.25).min(30.0);
        let up = 2.0 * (room - above);
        let most = aside.min(up) / half.max(0.1);
        let craft = if most >= 60.0 {
            Craft::Liner
        } else if most >= 42.0 {
            Craft::Propeller
        } else {
            Craft::Airship
        };
        let speed = most.clamp(Self::SLOW, craft.cruise());
        // The craft leaves before the banner, and comes in before it from the other side.
        let ahead = (craft.tail() * 2 + Self::ROPE) as f32;
        let gone = art.0 * 0.5 + w * 0.5 + ahead - speed * half;
        let away = gone.max(0.0) / craft.cruise() + Self::EASE;
        Self {
            craft,
            half,
            speed,
            away,
            above,
        }
    }

    /// Whether any of it may be in the picture `t` seconds from the middle of the line.
    fn seen(&self, t: f32) -> bool {
        t.abs() < self.half + self.away
    }

    /// How far it has flown `t` seconds from the middle of the line.
    fn flown(&self, t: f32) -> f32 {
        let after = (t.abs() - self.half).max(0.0);
        let eased = if after < Self::EASE {
            after * after / (2.0 * Self::EASE)
        } else {
            after - Self::EASE * 0.5
        };
        (self.speed * t.abs() + (self.craft.cruise() - self.speed) * eased).copysign(t)
    }
}

/// A craft that flies up and to the left with the line on a banner behind it.
#[allow(clippy::too_many_arguments)]
fn tow(
    line: &Line,
    now: f32,
    wall: f32,
    cam: (f32, f32),
    art: (f32, f32),
    night: f32,
    sky: &mut Vec<SkyObj>,
    out: &mut Vec<Stamp>,
    shadow: &mut Vec<(i32, i32)>,
) {
    const ALT: f32 = 96.0;
    let t = now - (line.start + line.end) * 0.5;
    let Some(row) = line.rows.first() else {
        return;
    };
    let (w, h) = (row.width + 14, EM + 8);
    let flight = Flight::new(line.end - line.start, (w, h), art);
    if !flight.seen(t) {
        return;
    }
    let gap = flight.craft.tail() + Flight::ROPE;
    // The middle of the banner crosses the middle of the picture halfway through the line.
    let flown = flight.flown(t);
    let ahead = (w / 2 + gap) as f32;
    let (px, py) = (
        cam.0 - flown - ahead,
        cam.1 + flight.above + (flown + ahead) * 0.5,
    );
    sky.push(SkyObj {
        kind: flight.craft.kind(),
        gx: px,
        gy: py - ALT,
        alt: ALT,
        hx: -1.0,
        hz: 0.0,
        liv_ramp: R_FRED,
        trail: false,
        nav: night > 0.3,
        beam: 0.0,
        ph: 30.0,
        count: 1,
        vform: false,
    });
    let shade = |ramp: usize, step: i32| ramp as i32 * 5 + step;
    let (cloth, on, off) = if night > 0.4 {
        (shade(R_OUT, 1), shade(R_NEONC, 4), shade(R_LIGHT, 1))
    } else {
        (shade(R_WHITE, 4), shade(R_FRED, 2), shade(R_OUT, 1))
    };
    let mut set = HashMap::new();
    for l in &row.letters {
        for (gx, gh) in l.glyph.pixels() {
            set.insert((l.x + gx, gh), if now >= l.sung { on } else { off });
        }
    }
    let base = |u: i32| {
        let far = u as f32 / w as f32;
        let wave = ((u as f32 * 0.055 - wall * 5.0).sin() * (0.6 + 2.6 * far)).round() as i32;
        (
            px.round() as i32 + gap + u,
            py.round() as i32 - (gap + u) / 2 + wave,
        )
    };
    for u in -Flight::ROPE..0 {
        let (x, y) = base(u);
        out.push(Stamp {
            x,
            y,
            col: shade(R_OUT, 2),
        });
    }
    for u in 0..w {
        let (x, y) = base(u);
        for v in 0..h {
            let col = match set.get(&(u - 7, v - 4)) {
                Some(&col) => col,
                None if v < 2 || v >= h - 2 => shade(R_FRED, 2),
                None => cloth,
            };
            out.push(Stamp {
                x,
                y: y + v - h / 2,
                col,
            });
        }
        shadow.extend((0..h / 3).map(|v| (x + 40, y - ALT as i32 + v)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::world::WorldConfig;
    use super::*;

    fn line(start: f32, end: f32, text: &str) -> LyricLine {
        let words = vec![LyricWord {
            start,
            end,
            text: text.to_string(),
        }];
        LyricLine { start, end, words }
    }

    fn set(lines: Vec<LyricLine>) -> Vec<Line> {
        let song = SongLyrics {
            style: LyricStyle::Projected,
            lines,
        };
        set_lines(&song, Fit::of((481, 271)))
    }

    /// The glyphs of `lines` that can be seen, in the order they are shown.
    fn ink(lines: &[Line]) -> Vec<*const u8> {
        let letters = lines.iter().flat_map(|l| &l.rows).flat_map(|r| &r.letters);
        letters
            .filter(|l| l.glyph.pixels().next().is_some())
            .map(|l| l.glyph.bits.as_ptr())
            .collect()
    }

    fn ink_of(text: &str) -> Vec<*const u8> {
        let glyphs = text.chars().filter_map(glyph);
        glyphs
            .filter(|g| g.pixels().next().is_some())
            .map(|g| g.bits.as_ptr())
            .collect()
    }

    #[test]
    fn a_truncated_bundled_font_omits_the_glyph() {
        let font = crate::assets::pixel_font().unwrap();
        let entries = 4 + font_u32(font, 0).unwrap() * ENTRY;
        for end in [0, 3, 4, entries] {
            assert!(glyph_in(&font[..end], 'A').is_none());
        }
    }

    #[test]
    fn malformed_font_offsets_are_rejected() {
        assert!(font_u32(&[], usize::MAX).is_none());
        assert!(glyph_in(&[255; 4], 'A').is_none());
        // One entry for 'A' with a bitmap offset of u32::MAX and one byte of pixels.
        let font = &[
            1, 0, 0, 0, b'A', 0, 0, 0, 255, 255, 255, 255, 1, 1, 1, 0, 128,
        ];
        assert!(glyph_in(font, 'A').is_none());
    }

    #[test]
    fn the_font_covers_the_scripts_of_most_lyrics() {
        let accents = "ÀÉÎÕÜÇçĘęŚŞİĞŘẾỘ가힣ЁжΩ";
        for c in "眠れない夜ヰ世界情緒这难aZé!"
            .chars()
            .chain(accents.chars())
        {
            assert!(glyph(c).is_some_and(|g| g.pixels().count() > 0), "{c}");
        }
        assert!(glyph('\u{10ffff}').is_none());
        // The letters under the accents are shorter, but the accents still tell them apart.
        let pixels = |c| glyph(c).unwrap().pixels().collect::<Vec<_>>();
        for (a, b) in [('Š', 'Ṡ'), ('Ắ', 'Ẳ'), ('É', 'È'), ('Ş', 'Ṣ')] {
            assert_ne!(pixels(a), pixels(b), "{a} {b}");
        }
        // Every glyph lies in the bytes of the font, and within the font's height.
        let font = crate::assets::pixel_font().unwrap();
        for n in 0..font_u32(font, 0).unwrap() {
            let code = font_u32(font, 4 + n * ENTRY).unwrap();
            let c = char::from_u32(code as u32).unwrap();
            let g = glyph(c).unwrap();
            assert!(
                g.pixels().all(|(x, y)| x >= 0 && (0..EM).contains(&y)),
                "{c}"
            );
        }
    }

    #[test]
    fn a_line_without_its_letters_is_left_out_but_not_one_without_its_signs() {
        let shown = |text| !set(vec![line(1.0, 4.0, text)]).is_empty();
        assert!(shown("Hi🎵"));
        assert!(shown("Hi"));
        assert!(!shown("🎵"));
        assert!(!shown("مرحبا"));
        assert!(!shown("Љиљана"));
    }

    #[test]
    fn long_lines_break_into_short_rows_and_keep_every_letter() {
        let text = "君の細い喉が跳ねるのを泣き出しそうな眼で見ていた and the rest of it";
        let lines = set(vec![line(0.0, 9.0, text)]);
        assert!(lines.len() > 1);
        for l in &lines {
            assert!((1..=MAX_ROWS).contains(&l.rows.len()));
            assert!(
                l.rows
                    .iter()
                    .all(|r| r.width <= Fit::of((481, 271)).row && !r.letters.is_empty())
            );
        }
        for pair in lines.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
        assert_eq!(ink(&lines), ink_of(text));
        // Brackets in brackets, and one that is not closed, neither lose nor repeat a letter.
        for text in [
            "Hello this is a long line (outer (inner text here) tail) and after",
            "Hello this is a long line (that never ends, and has (more in it",
            "((AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA))",
        ] {
            assert_eq!(
                ink(&set(vec![line(0.0, 7.0, text)])),
                ink_of(text),
                "{text}"
            );
        }
    }

    #[test]
    fn a_slow_line_is_cut_between_its_phrases_and_stays_until_it_is_sung() {
        let mut song: Vec<_> = (0..8)
            .map(|n| line(n as f32 * 6.0, 0.0, &"光の溢れる昼夜の町"[..27 - n % 2 * 3]))
            .collect();
        song.push(line(48.0, 0.0, "君が歌を口ずさんだ 夜に雨が降り出す"));
        song.push(line(59.0, 0.0, "光の町"));
        for n in 0..song.len() - 1 {
            song[n].end = song[n + 1].start;
        }
        song[9].end = 62.0;
        let lines = set(song);
        let slow = |l: &&Line| (48.0..58.9).contains(&l.start);
        let parts: Vec<&Line> = lines.iter().filter(slow).collect();
        let text = |l: &Line| -> String {
            let letters = l.rows.iter().flat_map(|r| &r.text);
            letters.map(|t| t.0).filter(|&c| c != ' ').collect()
        };
        let texts: Vec<String> = parts.iter().map(|l| text(l)).collect();
        assert_eq!(texts, ["君が歌を口ずさんだ", "夜に雨が降り出す"]);
        assert_eq!(parts[0].end, parts[1].start);
        assert!(parts[1].end > 48.0 + LONGEST + 2.0, "{}", parts[1].end);
    }

    #[test]
    fn a_long_note_in_a_word_does_not_cut_it() {
        let song = "君が手を差し伸べた 光で影が生まれる";
        let times = [
            0.0, 0.4, 0.7, 1.1, 1.4, 2.1, 2.8, 3.2, 4.6, 4.6, 5.6, 6.4, 6.7, 7.8, 8.5, 8.8, 9.9,
            10.3,
        ];
        let words: Vec<(f32, f32, String)> = (song.chars().zip(times))
            .filter(|(c, _)| *c != ' ')
            .map(|(c, t)| (1.0 + t, 1.0 + t, c.to_string()))
            .collect();
        let mut words: Vec<_> = words.iter().map(|w| (w.0, w.1, w.2.as_str())).collect();
        words[8].2 = "た ";
        let lines = set(vec![worded(1.0, 12.0, &words)]);
        let starts: String = (lines.iter())
            .map(|l| l.rows[0].text.iter().find(|t| t.0 != ' ').unwrap().0)
            .collect();
        assert!(starts.contains('光') && !starts.contains('た'), "{starts}");
    }

    #[test]
    fn a_slow_line_without_times_or_phrases_is_cut_in_the_middle() {
        let text = timed(&line(0.0, 11.0, "とはできないのでしょう"), 11.0, f32::MAX);
        let text = text.unwrap();
        let cut: Vec<usize> = breaths(&text, 11.0).iter().map(|t| t.0.len()).collect();
        assert!(cut.len() > 1 && cut.iter().all(|&n| n >= 4), "{cut:?}");
    }

    #[test]
    fn scraps_of_words_are_told_from_whole_ones() {
        let fit = |row| Fit {
            row: row * EM + 1,
            rows: 1,
            towed: 0,
        };
        let torn = |text: &str, row| {
            let text = timed(&line(0.0, 6.0, text), 6.0, f32::MAX).unwrap();
            is_torn(&lit(&text, 0.0, 6.0, fit(row)))
        };
        assert!(torn("wonderful", 2));
        assert!(!torn("wonderful day", 6));
        assert!(torn("溢れる", 1));
        assert!(!torn("光の町へ", 3));

        let held = [(0.0, 2.0, "光の町へ"), (2.0, 7.0, "星")];
        let text = timed(&worded(0.0, 7.0, &held), 7.0, f32::MAX).unwrap();
        assert!(!is_torn(&lit(&text, 0.0, 7.0, fit(4))));
    }

    /// What is shown one after the other, with `/` between rows and no blanks around them.
    fn screens(lines: &[Line]) -> Vec<String> {
        let row = |r: &Row| r.text.iter().map(|t| t.0).collect::<String>();
        let rows = |l: &Line| l.rows.iter().map(|r| row(r).trim().to_string()).collect();
        let rows: Vec<Vec<String>> = lines.iter().map(rows).collect();
        rows.iter().map(|r| r.join("/")).collect()
    }

    #[test]
    fn a_line_is_cut_where_the_singer_pauses_and_no_word_moves() {
        type Words<'a> = &'a [(f32, f32, &'a str)];
        let cases: [(Words, &[&str]); 17] = [
            (
                &[
                    (1.0, 1.12, "光 "),
                    (1.12, 3.4, "春风明月"),
                    (6.0, 10.0, "星夜海山"),
                ],
                &["光 春风明月", "星夜海山"],
            ),
            (
                &[
                    (1.0, 1.4, "ああ、"),
                    (1.4, 4.0, "君と歩いていた"),
                    (8.5, 10.5, "夜空の下で"),
                ],
                &["ああ、君と/歩いていた", "夜空の下で"],
            ),
            (
                &[
                    (0.0, 0.3, "I "),
                    (0.3, 0.7, "wait "),
                    (0.7, 1.0, "for "),
                    (1.0, 1.4, "you "),
                    (1.4, 1.8, "and "),
                    (5.8, 6.2, "then "),
                    (6.2, 6.6, "you "),
                    (6.6, 7.1, "walk "),
                    (7.1, 8.5, "away"),
                ],
                &["I wait/for you and", "then/you walk away"],
            ),
            // The words of the song stay whole, also where nothing but their times tells of them.
            (
                &[(1.0, 3.0, "我们"), (3.0, 9.0, "中华人民共和国")],
                &["我们", "中华人民共和国"],
            ),
            (
                &[(1.0, 3.0, "此刻"), (3.0, 9.0, "不可思议")],
                &["此刻", "不可思议"],
            ),
            // A last letter of its own is shown with what is sung before it.
            (
                &[
                    (1.0, 1.6, "月 "),
                    (1.6, 2.0, "天"),
                    (2.0, 2.3, "空"),
                    (2.3, 2.6, "光"),
                    (2.6, 8.0, "影"),
                    (8.0, 9.0, "夜"),
                ],
                &["月 天空光", "影夜"],
            ),
            (
                &[(1.0, 2.5, "hello "), (2.5, 9.5, "wonderful")],
                &["hello", "wonderful"],
            ),
            // Words without a length, and words that last until the next one, hide the pause.
            (
                &[
                    (1.0, 1.0, "君"),
                    (1.5, 1.5, "が"),
                    (2.0, 2.0, "見た"),
                    (2.5, 2.5, "夜空"),
                    (7.0, 7.0, "星の"),
                    (7.5, 7.5, "光が"),
                    (8.0, 9.5, "降る"),
                ],
                &["君が見た夜空", "星の光が降る"],
            ),
            (
                &[
                    (1.0, 1.5, "君"),
                    (1.5, 2.0, "が"),
                    (2.0, 2.5, "見た"),
                    (2.5, 3.0, "夜"),
                    (3.0, 7.0, "空"),
                    (7.0, 7.5, "星の"),
                    (7.5, 8.0, "光が"),
                    (8.0, 9.5, "降る"),
                ],
                &["君が見た夜空", "星の光が降る"],
            ),
            // A last letter that is held has time of its own.
            (
                &[
                    (1.0, 2.0, "春風"),
                    (2.0, 3.0, "明月"),
                    (3.0, 4.0, "星海"),
                    (4.0, 6.0, "光影"),
                    (8.0, 12.0, "夜"),
                ],
                &["春風明月星海光影", "夜"],
            ),
            // A word stays whole however long it is sung.
            (
                &[
                    (1.0, 2.0, "Oh "),
                    (2.0, 12.0, "Hallelujah "),
                    (12.0, 13.0, "now"),
                ],
                &["Oh Hallelujah/now"],
            ),
            (
                &[(1.0, 8.4, "wonderful "), (8.4, 9.8, "day")],
                &["wonderful", "day"],
            ),
            (
                &[
                    (1.0, 3.0, "我们"),
                    (3.0, 11.0, "中华人民共和国"),
                    (11.0, 12.5, "万岁"),
                ],
                &["我们", "中华人民共和国", "万岁"],
            ),
            (
                &[(1.0, 9.0, "不可思议"), (9.0, 9.8, "世界")],
                &["不可思议世界"],
            ),
            // A short word is not on its own, as the long one beside it would be lit late.
            (
                &[
                    (1.0, 1.12, "光 "),
                    (1.12, 9.0, "春风明月"),
                    (9.0, 9.15, "星"),
                ],
                &["光 春风明月星"],
            ),
            // A word of two scripts is one all the same.
            (
                &[(1.0, 3.0, "昨日"), (3.0, 10.0, "東京タワー")],
                &["昨日", "東京タワー"],
            ),
            // A blank at the front of a word is not sung.
            (
                &[
                    (1.0, 2.0, "I wait"),
                    (2.0, 3.0, " for you"),
                    (7.5, 9.5, " then go"),
                ],
                &["I wait for you", "then go"],
            ),
        ];
        for (words, expected) in cases {
            let (start, end) = (words[0].0, words[words.len() - 1].1);
            let song = worded(start, end, words);
            let given = timed(&song, end, f32::MAX).unwrap();
            let lines = set(vec![song]);
            assert_eq!(screens(&lines), expected);
            let letters = lines.iter().flat_map(|l| &l.rows).flat_map(|r| &r.letters);
            let shown: Vec<f32> = letters
                .filter(|l| l.glyph.width > 0)
                .map(|l| l.sung)
                .collect();
            let given: Vec<f32> = (given.iter().filter(|t| t.0 != ' ')).map(|t| t.2).collect();
            assert_eq!(shown, given, "{expected:?}");
            for l in &lines {
                let letters = l.rows.iter().flat_map(|r| &r.letters);
                let mut sung = letters.map(|l| l.sung);
                assert!(sung.all(|t| (l.start..=l.end).contains(&t)), "{expected:?}");
            }
        }
    }

    #[test]
    fn a_slow_line_of_few_letters_is_shown_until_it_is_sung() {
        for letters in 1..5 {
            let six = |n: usize| line(n as f32 * 6.0, (n + 1) as f32 * 6.0, "春天");
            let mut song: Vec<_> = (0..6).map(six).collect();
            song.push(line(36.0, 48.0, &"花".repeat(letters)));
            let lines = set(song);
            let slow: Vec<&Line> = lines.iter().filter(|l| l.start >= 36.0).collect();
            for pair in slow.windows(2) {
                assert_eq!(pair[0].end, pair[1].start);
            }
            let last = slow[slow.len() - 1];
            assert!(last.rest.is_none_or(|t| t <= last.end), "{:?}", last.rest);
            // Each letter takes almost four seconds.
            assert!(
                last.end >= 48.0_f32.min(36.0 + 3.9 * letters as f32),
                "{}",
                last.end
            );
        }
    }

    #[test]
    fn a_line_is_cut_between_phrases_of_many_kinds_but_not_into_scraps() {
        let shown = |text: &str, cells: i32| {
            let fit = Fit {
                row: cells * EM + 1,
                rows: 1,
                towed: 0,
            };
            let text = timed(&line(1.0, 5.0, text), 5.0, f32::MAX).unwrap();
            screens(&lit(&text, 1.0, 5.0, fit))
        };
        assert_eq!(shown("日々 過ぎていく夜空", 7), ["日々", "過ぎていく夜空"]);
        assert_eq!(
            shown("君が好き！ 夜空を見上げ", 7),
            ["君が好き！", "夜空を見上げ"]
        );
        assert_eq!(shown("君の声が My love", 6), ["君の声が", "My love"]);
        assert_eq!(
            shown("I see the 夜空 and my stars", 6),
            ["I see", "the 夜空", "and my stars"]
        );
        // `风` would be gone before it is read.
        assert_eq!(shown("风 蓝天大海", 3), ["风 蓝", "天大海"]);
        assert_eq!(shown("오늘도 나는 너를", 6), ["오늘도", "나는 너를"]);
    }

    #[test]
    fn phrases_are_never_empty_and_the_wait_before_one_is_not_its_time() {
        let fit = |cells: i32| Fit {
            row: cells * EM + 1,
            rows: 1,
            towed: 0,
        };
        let cut = |words: &[(f32, f32, &str)], cells| -> Vec<String> {
            let end = words[words.len() - 1].1;
            let text = timed(&worded(0.0, end, words), end, f32::MAX).unwrap();
            let pieces = phrases(&text, fit(cells), end).into_iter();
            pieces.map(|p| p.iter().map(|t| t.0).collect()).collect()
        };
        let short = [
            (0.0, 2.0, "春風明月花 "),
            (2.0, 2.4, "星夜海山空 "),
            (2.4, 5.0, "光影雨雪雲"),
        ];
        assert_eq!(cut(&short, 5), ["春風明月花", " 星夜海山空 光影雨雪雲"]);
        let after_a_wait = [
            (0.0, 2.0, "春風明月花 "),
            (5.0, 5.2, "星夜 "),
            (5.2, 7.0, "光影雨雪雲"),
        ];
        assert_eq!(cut(&after_a_wait, 6), ["春風明月花", " 星夜 光影雨雪雲"]);
    }

    #[test]
    fn a_last_word_that_says_how_long_it_is_held_stays_as_long() {
        let words = [(1.0, 3.0, "I "), (3.0, 14.0, "wonderful")];
        let end = |lines: Vec<LyricLine>| set(lines).last().unwrap().end;
        assert_eq!(end(vec![worded(1.0, 14.0, &words)]), 14.0);
        let few = [(1.0, 3.0, "风"), (3.0, 14.0, "月")];
        assert_eq!(end(vec![worded(1.0, 14.0, &few)]), 14.0);
        // Here it only goes on until the next line, or for ever.
        let next = line(14.0, 15.0, "い");
        let lines = set(vec![worded(1.0, 14.0, &words), next]);
        assert!(lines[lines.len() - 2].end < 13.0);
        let words = [(1.0, 3.0, "I "), (3.0, 6000.0, "wonderful")];
        assert!(end(vec![worded(1.0, 6000.0, &words)]) < 13.0);
    }

    #[test]
    fn words_that_are_not_shown_do_not_keep_a_line() {
        let long = "あ".repeat(LINE_LETTERS);
        let end = |last: (f32, f32, &str), long: &str| {
            let words = [(1.0, 2.0, "君と "), (2.0, 4.0, long), last];
            let lines = set(vec![worded(1.0, 30.0, &words)]);
            lines.last().unwrap().end
        };
        for long in ["夜空", &long] {
            let without = end((4.0, 4.0, ""), long);
            assert!(without <= 2.0 + LONGEST);
            for unseen in [" ", "\u{1f3b5}", "\u{7}"] {
                assert_eq!(end((20.0, 30.0, unseen), long), without, "{unseen:?}");
            }
        }
        assert_eq!(end((20.0, 30.0, "星"), &long), 2.0 + LONGEST);
        assert_eq!(end((20.0, 30.0, "星"), "夜空"), 30.0);
        // The only one that is shown keeps its time.
        let late = worded(1.0, 30.0, &[(1.0, 2.0, ""), (20.0, 30.0, "星")]);
        let lines = set(vec![late, line(30.0, 32.0, "い")]);
        assert_eq!(lines[0].rows[0].letters[0].sung, 20.0);
        assert!(lines[0].end > 21.0);
    }

    #[test]
    fn phrases_do_not_take_the_time_of_a_letter() {
        let words: Vec<(f32, f32, &str)> = [
            (0.0, "君"),
            (0.2, "の"),
            (0.4, "声"),
            (1.0, "が "),
            (1.15, "夜"),
            (1.9, "空"),
            (2.7, "に"),
            (3.4, "響"),
        ]
        .map(|(t, c)| (1.0 + t, 1.0 + t, c))
        .to_vec();
        for cells in 2..8 {
            let fit = Fit {
                row: cells * EM + 1,
                rows: 1,
                towed: 0,
            };
            let text = timed(&worded(1.0, 6.0, &words), 6.0, f32::MAX).unwrap();
            let by_phrase = hurried(&parts(&text, fit, 6.0), 6.0);
            let as_written = hurried(&share_out([&*text].into_iter(), fit), 6.0);
            assert!(by_phrase <= as_written, "{cells}");
        }
    }

    #[test]
    fn a_cut_word_is_known_in_every_script() {
        let cut = |before: char, after: char| {
            let t = |c| (c, glyph(c).unwrap(), 0.0, None);
            cuts_word(&[t(before), t(after)], 1)
        };
        for pair in ["nd", "éi", "ив", "랑해", "ンピ", "ュー", "溢れ", "日々"] {
            let mut pair = pair.chars();
            assert!(cut(pair.next().unwrap(), pair.next().unwrap()), "{pair:?}");
        }
        for pair in ["京の", "君が", "光夜", "の空", "d ", " い", "、君"] {
            let mut pair = pair.chars();
            assert!(!cut(pair.next().unwrap(), pair.next().unwrap()), "{pair:?}");
        }
    }

    /// A line of `(start, end, text)` words.
    fn worded(start: f32, end: f32, words: &[(f32, f32, &str)]) -> LyricLine {
        let word = |&(start, end, text): &(f32, f32, &str)| LyricWord {
            start,
            end,
            text: text.to_string(),
        };
        LyricLine {
            start,
            end,
            words: words.iter().map(word).collect(),
        }
    }

    #[test]
    fn every_word_of_a_long_line_is_lit_while_it_is_sung() {
        let words = [
            (1.0, 5.0, "光の溢れる昼夜の町に立つ人と影と"),
            (9.0, 13.0, "君の細い喉が跳ねるのを見ていた夜"),
            (13.0, 17.0, "泣き出しそうな眼で僕は歌っている"),
        ];
        let lines = set(vec![worded(1.0, 17.0, &words)]);
        let text: String = words.iter().map(|w| w.2).collect();
        assert!(ink(&lines) == ink_of(&text));
        for l in &lines {
            assert!(l.end > l.start && l.end - l.start <= LONGEST);
            for letter in l.rows.iter().flat_map(|r| &r.letters) {
                assert!((l.start - 0.01..=l.end + 0.01).contains(&letter.sung));
            }
        }
    }

    #[test]
    fn a_part_without_time_leaves_the_others_theirs() {
        let words = [(1.0, 5.0, "光"), (10.0, 14.0, "夜"), (16.95, 17.0, "僕")];
        let song = worded(1.0, 17.0, &words);
        // With room for it, a word without time has the place of the one before it.
        let lines = set(vec![song.clone()]);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].rows[0].letters[1].sung, 16.95);
        let fit = Fit {
            row: EM + 1,
            rows: 1,
            towed: 0,
        };
        let lines = lit(&timed(&song, 17.0, f32::MAX).unwrap(), 1.0, 17.0, fit);
        assert_eq!(lines.len(), 3);
        for (l, sung) in lines.iter().zip([1.0, 10.0, 16.5]) {
            assert!(l.start <= sung && sung < l.end);
            assert!((l.rows[0].letters[0].sung - sung).abs() < 0.01);
            assert!(l.end - l.start > 0.49);
        }
    }

    #[test]
    fn a_timed_part_before_clipped_ones_is_lit_when_it_is_sung() {
        let (sung, clipped) = ("乙".repeat(16), "丙".repeat(32));
        let words = [
            (1.0, 1.0, "甲"),
            (10.0, 13.0, &*sung),
            (13.0, 16.0, &*clipped),
        ];
        let next = line(13.0, 14.0, "い");
        let lines = set(vec![worded(1.0, 16.0, &words), next]);
        assert!(ink(&lines) == ink_of(&format!("甲{sung}{clipped}い")));
        let letter = &lines[1].rows[0].letters[0];
        assert!(letter.glyph.bits.as_ptr() == glyph('乙').unwrap().bits.as_ptr());
        assert!((letter.sung - 10.0).abs() < 0.01);
        assert!(lines[1].start <= 10.0 && lines[1].end >= 11.4);
        assert!(lines.iter().all(|l| l.end - l.start >= 0.7));
    }

    #[test]
    fn a_new_plan_lets_a_building_that_falls_land_in_its_time() {
        let song = Arc::new(SongLyrics {
            style: LyricStyle::Projected,
            lines: vec![line(1.0, 5.0, "眠れない")],
        });
        let mut lyrics = CityLyrics::new(song, (481, 271));
        let (timeline, layout) = (Timeline::new(), LayoutCache::new());
        for (goes_on, kept) in [(true, Some(&5.3)), (false, None)] {
            lyrics.holds = HashMap::from([((0, 0), 5.3), ((1, 0), 4.0), ((2, 0), 8.0)]);
            lyrics.replan(5.1, goes_on, &timeline, &layout);
            assert_eq!(lyrics.holds.get(&(0, 0)), kept);
            assert_eq!(lyrics.holds.len(), usize::from(goes_on));
        }
    }

    #[test]
    fn a_line_that_moves_lets_what_waited_for_it_land() {
        let song = Arc::new(SongLyrics {
            style: LyricStyle::Projected,
            lines: vec![line(9.0, 14.0, "眠れない"), line(14.0, 19.0, "街の夜")],
        });
        let mut lyrics = CityLyrics::new(song, (481, 271));
        let mut layout = LayoutCache::new();
        let seed = 21;
        let forced_style = -1;
        layout.update(-128, -128, WorldConfig { seed, forced_style });
        // Nothing is scheduled before it is far off.
        let timeline = Timeline::new();
        let built = |at: &(i32, i32)| {
            let a = layout.get(at.0, at.1);
            a.cat != CAT_NONE && anchor_of(a) == *at && timeline.schedule_cell(a).0 > 2.0
        };
        let mut all = (-40..40).flat_map(|x| (-40..40).map(move |z| (x, z)));
        let anchor = all.find(built).unwrap();
        let site = |cells| {
            Some(Site {
                corner: anchor,
                run: Run::Up,
                cells,
                on_road: false,
            })
        };
        lyrics.lines[0].site = site(vec![anchor]);
        let waiting = lyrics.waiting(0, 1.0, &timeline, &layout);
        assert!(waiting.iter().any(|w| w.0 == anchor));
        defer(&mut lyrics.holds, waiting);
        assert!(lyrics.holds[&anchor] > 14.0);
        lyrics.leave(0, 1.0, &timeline, &layout);
        assert!((1.0 + LANDS..5.0).contains(&lyrics.holds[&anchor]));
        // Another line that is there still keeps it waiting.
        lyrics.lines[0].site = site(vec![anchor]);
        lyrics.lines[1].site = site(vec![anchor]);
        lyrics.leave(0, 1.0, &timeline, &layout);
        assert!(lyrics.holds[&anchor] > 19.0);
    }

    #[test]
    fn a_line_before_a_break_is_sung_as_fast_as_the_others() {
        let song = |others: usize| {
            let mut lines: Vec<_> = (0..others)
                .map(|n| line(3.0 * n as f32, 3.0 * n as f32 + 3.0, "夜の街を歩いて行く人"))
                .collect();
            let start = 3.0 * others as f32;
            lines.push(line(start, start + 20.0, "朝の街を歩いて行く人"));
            let last = set(lines).into_iter().filter(|l| l.start >= start - 0.01);
            let sung = last.flat_map(|l| l.rows).flat_map(|r| r.letters);
            sung.map(|l| l.sung - start).fold(0.0, f32::max)
        };
        // It has about the time of the others, not all of its own.
        let last = song(8);
        assert!((2.0..4.0).contains(&last), "{last}");
        // Too few lines say nothing.
        assert!(song(2) > 5.0);
    }

    #[test]
    fn words_that_share_one_time_light_up_one_after_the_other() {
        let sung = |song: LyricLine| -> Vec<f32> {
            let lines = set(vec![song]);
            let letters = lines[0].rows.iter().flat_map(|r| &r.letters);
            letters.map(|l| l.sung).collect()
        };
        let tied = worded(1.0, 7.0, &[(1.0, 1.0, "光"), (1.0, 1.0, "夜")]);
        assert_eq!(sung(tied), sung(line(1.0, 7.0, "光夜")));
        // A file that gives only the starts has the last word end with the line.
        let tied = worded(1.0, 7.0, &[(1.0, 1.0, "光"), (1.0, 7.0, "夜")]);
        assert_eq!(sung(tied), sung(line(1.0, 7.0, "光夜")));
    }

    #[test]
    fn no_word_is_lost_whatever_the_times_are() {
        let mut seed = 7_u32;
        let mut below = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        for case in 0..3000 {
            let end = 2.0 + below(24) as f32;
            let mut at = 1.0;
            let mut words = Vec::new();
            for _ in 0..1 + below(5) {
                // Tied, close together, far apart, or after the line.
                at += [0.0, 0.02, 0.4, 3.0, 9.0][below(5) as usize];
                let long = [0.0, 0.3, 4.0][below(3) as usize];
                words.push((at, at + long, "夜".repeat(1 + below(20) as usize)));
            }
            let text: String = words.iter().map(|w| w.2.as_str()).collect();
            let words: Vec<_> = words.iter().map(|w| (w.0, w.1, &*w.2)).collect();
            let lines = set(vec![worded(1.0, end, &words)]);
            assert!(ink(&lines) == ink_of(&text), "{case}: {words:?} to {end}");
            let mut last = 1.0;
            for l in &lines {
                let lit = l.end - l.start;
                assert!(l.start >= last - 0.001 && l.end <= end + 0.001, "{case}");
                let least = ((end - 1.0) / lines.len() as f32).min(0.3);
                // The last letter is there for long enough to be read.
                let sung = l.rows.iter().flat_map(|r| &r.letters).map(|l| l.sung);
                let most = LONGEST.max(sung.fold(0.0, f32::max) - l.start + PART);
                // The last word can say that it is held for longer.
                let held = if l.end == lines[lines.len() - 1].end {
                    words[words.len() - 1].1 - l.start
                } else {
                    0.0
                };
                let most = most.max(held);
                assert!(lit > least - 0.001 && lit <= most + 0.001, "{case}: {lit}");
                last = l.end;
            }
        }
    }

    #[test]
    fn words_without_times_of_their_own_are_not_lost() {
        let words = [
            "光の溢れる昼夜の町に立つ人と影と",
            "君の細い喉が跳ねるのを見ていた夜",
            "泣き出しそうな眼で僕は歌っている",
        ];
        for at in [1.0, 6.9, 30.0] {
            let tied = words.map(|w| (at, at, w));
            // Also when the next line begins before the words are sung.
            let next = line(7.0, 8.0, "い");
            let lines = set(vec![worded(1.0, 7.0, &tied), next]);
            assert!(ink(&lines) == ink_of(&(words.concat() + "い")), "{at}");
            assert!(lines.iter().all(|l| l.end - l.start >= 0.5), "{at}");
        }
    }

    #[test]
    fn a_row_does_not_break_inside_a_word_that_fits() {
        let words = "wonderful everything together";
        let all: Vec<Timed> = words
            .chars()
            .map(|c| (c, glyph(c).unwrap(), 0.0, None))
            .collect();
        let rows = break_rows(&all, Fit::of((481, 271)).row);
        let lengths: Vec<usize> = rows.iter().map(|(r, _)| r.letters.len()).collect();
        let whole = |n: usize| words.split(' ').any(|w| w.len() == n) || n > 10;
        assert!(
            rows.len() > 1 && lengths.iter().all(|&n| whole(n)),
            "{lengths:?}"
        );
    }

    #[test]
    fn rows_break_where_the_sentence_does() {
        let shown = |text: &str| -> Vec<Vec<String>> {
            let mut left = text.chars().filter(|&c| c != ' ');
            let lines = set(vec![line(0.0, 6.0, text)]);
            let row = |r: &Row| {
                let ink = r
                    .letters
                    .iter()
                    .filter(|l| l.glyph.pixels().next().is_some());
                left.by_ref().take(ink.count()).collect()
            };
            let mut row = row;
            lines
                .iter()
                .map(|l| l.rows.iter().map(&mut row).collect())
                .collect()
        };
        assert_eq!(
            shown("Riding the endless sky"),
            [["Riding", "theendlesssky"]]
        );
        for text in [
            "With the sunrise caught on his wings",
            "Like a wind flowing far and wide",
            "I will die before I walk away, walk away",
        ] {
            for row in shown(text).concat() {
                let leans = ["the", "his", "a", "on", "and", "I"];
                assert!(!leans.iter().any(|w| row.ends_with(w)), "{text}: {row}");
            }
        }
        assert_eq!(shown("He commands every roaring storm")[0], ["Hecommands"]);
        let with_translation = shown("Esto liber, oh, esto liber (Be free, oh, be free)");
        assert!(
            with_translation
                .iter()
                .any(|part| part[0].starts_with("(Be")),
            "{with_translation:?}"
        );
        assert_eq!(
            shown("核融合炉に飛び込んでみたい"),
            [["核融合炉に", "飛び込んでみたい"]]
        );
    }

    #[test]
    fn a_translation_that_begins_with_its_line_is_left_out() {
        let lines = set(vec![line(1.0, 5.0, "眠れない"), line(1.0, 5.0, "睡不着")]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].rows[0].letters.len(), 4);
    }

    #[test]
    fn letters_light_up_in_order_within_their_line() {
        let mut timed = line(2.0, 6.0, "眠れ");
        timed.words[0].end = 3.0;
        timed.words.push(LyricWord {
            start: 5.0,
            end: 6.0,
            text: "ない".to_string(),
        });
        for l in set(vec![timed, line(8.0, 12.0, "午前二時")]) {
            let sung: Vec<f32> = l.rows[0].letters.iter().map(|l| l.sung).collect();
            assert!(sung.windows(2).all(|w| w[0] < w[1]), "{sung:?}");
            assert!(sung[0] >= l.start && sung[3] <= l.end);
            if l.start == 2.0 {
                assert_eq!(sung[2], 5.0);
            }
        }
    }

    #[test]
    fn a_plane_tows_repeated_lines_now_and_then() {
        let lines = (0..12).map(|n| {
            let start = n as f32 * 4.0;
            line(
                start,
                start + 4.0,
                if n % 2 == 0 {
                    "核融合炉にさ"
                } else {
                    ["あ", "い", "う", "え", "お", "か"][n / 2]
                },
            )
        });
        let lines = set(lines.collect());
        let towed: Vec<&Line> = lines.iter().filter(|l| l.towed).collect();
        assert_eq!(towed.len(), 2);
        assert!(towed[1].start - towed[0].end >= TOWED_EVERY);
        assert!(
            set(vec![line(0.0, 4.0, "一度だけ")])
                .iter()
                .all(|l| !l.towed)
        );
    }

    #[test]
    fn odd_times_and_empty_lines_do_no_harm() {
        let lines = set(vec![
            line(5.0, 5.0, "終わりのない"),
            line(3.0, 1.0, "逆さま"),
            line(4.0, 4.5, "   "),
            LyricLine {
                start: 9.0,
                end: 10.0,
                words: Vec::new(),
            },
            line(12.0, 12.0, "最後"),
        ]);
        assert_eq!(lines.len(), 3);
        assert!(
            lines
                .iter()
                .all(|l| l.end > l.start && l.end - l.start <= LONGEST)
        );
        assert!(set(Vec::new()).is_empty());
        for bad in [f32::NAN, f32::INFINITY] {
            let mut word = line(1.0, 4.0, "眠れない");
            word.words[0].start = bad;
            assert!(set(vec![line(bad, 4.0, "あ"), line(1.0, bad, "い"), word]).is_empty());
        }
    }

    #[test]
    fn lines_that_make_no_sense_stay_small() {
        for text in ["(", "\u{3099}", "か\u{3099}", "a", "（あ"] {
            let text = text.repeat(10_000);
            let lines = set(vec![line(0.0, 6.0, &text), line(9.0, 9.1, &text)]);
            let letters = lines.iter().flat_map(|l| &l.rows).map(|r| r.letters.len());
            assert!(letters.sum::<usize>() <= 2 * LINE_LETTERS);
        }
        let many = (0..10_000).map(|n| line(n as f32, n as f32 + 1.0, "あ"));
        assert!(set(many.collect()).len() <= SONG_LINES);
    }

    #[test]
    fn a_line_cut_short_by_the_next_one_stays_within_its_time() {
        let mut long = line(0.0, 1.0, &"一".repeat(16));
        long.end = 10.0;
        long.words.push(LyricWord {
            start: 8.0,
            end: 9.0,
            text: "(AAAAAAAA)".to_string(),
        });
        let lines = set(vec![long, line(3.0, 3.1, "short"), line(3.1, 6.0, "next")]);
        assert!(lines.len() >= 3);
        for l in &lines {
            assert!(l.start < l.end, "{} to {}", l.start, l.end);
            let mut sung = l.rows.iter().flat_map(|r| &r.letters).map(|l| l.sung);
            assert!(sung.all(|t| (l.start..=l.end).contains(&t)));
        }
        assert!(lines.windows(2).all(|l| l[0].end <= l[1].start));
        // A part with little time is still shown.
        let text = "(AAAAAAAA)B(AAAAAAAA)(AAAAAAAA)";
        assert_eq!(ink(&set(vec![line(0.0, 1.5, text)])), ink_of(text));
        // A line that begins with the next one has no time of its own.
        let lines = set(vec![line(5.0, 5.0, "♪"), line(5.0, 8.0, "hello")]);
        assert!(lines.iter().all(|l| l.start < l.end));
    }

    #[test]
    fn a_narrow_picture_gets_short_rows() {
        let text = "核融合炉に飛び込んでみたいと思う";
        for (width, cells) in [(481, 8), (136, 5), (96, 3), (81, 3)] {
            let song = SongLyrics {
                style: LyricStyle::Projected,
                lines: (0..9)
                    .map(|n| line(n as f32 * 30.0, n as f32 * 30.0 + 5.0, text))
                    .collect(),
            };
            let lines = set_lines(&song, Fit::of((width, 271)));
            let widest = lines.iter().flat_map(|l| &l.rows).map(|r| r.width).max();
            assert!(widest.unwrap() <= cells * EM + 1);
            let most = if width < 96 { 1 } else { MAX_ROWS };
            assert!(lines.iter().all(|l| l.rows.len() <= most));
            assert!(lines.iter().all(|l| !l.towed));
        }
    }

    #[test]
    fn the_line_that_is_sung_is_drawn_before_those_that_come() {
        let texts = ["あい", "うえ", "おか", "きく", "けこ", "さし"];
        let lines = (0..6).map(|n| {
            let start = 5.0 + n as f32 * 0.08;
            line(start, start + 0.08, &format!("{0}{0}{0}{0}{0}", texts[n]))
        });
        let mut city = CityLyrics::new(
            Arc::new(SongLyrics {
                style: LyricStyle::Projected,
                lines: lines.collect(),
            }),
            (481, 271),
        );
        assert_eq!(city.lines.len(), 6);
        for (n, l) in (0..).zip(&mut city.lines) {
            l.site = Some(Site {
                corner: (n, -n),
                run: Run::Up,
                cells: Vec::new(),
                on_road: false,
            });
        }
        let below = Below {
            origin: (0, 0),
            built: &|_, _| false,
            night: 1.0,
        };
        let tiles = city.tiles(5.01, &below);
        assert_eq!(tiles.len(), MAX_TILES);
        assert_eq!(tiles[0].at[0], 0.0);
    }

    #[test]
    fn a_banner_stays_in_the_picture_while_its_line_is_sung() {
        let arts = [
            (481.0f32, 271.0f32),
            (421.0, 237.0),
            (321.0, 181.0),
            (221.0, 166.0),
            (201.0, 161.0),
            (136.0, 241.0),
            (321.0, 91.0),
        ];
        for art in arts {
            let longest = Fit::of((art.0 as usize, art.1 as usize)).towed + 14;
            for w in [longest / 3, longest * 3 / 4, longest] {
                for length in [1.6f32, 3.0, 5.0, 7.0] {
                    let h = EM + 8;
                    let flight = Flight::new(length, (w, h), art);
                    let (aside, up) = (w as f32 * 0.5, w as f32 * 0.25 + h as f32 * 0.5);
                    for n in 0..=20 {
                        let flown = flight.flown(length * (n as f32 / 20.0 - 0.5));
                        let above = flight.above + flown * 0.5;
                        assert!(
                            flown.abs() + aside <= art.0 * 0.5
                                && above + up <= art.1 * 0.5
                                && above - up >= -art.1 * 0.5,
                            "{art:?} {w} {length} s: {flown}"
                        );
                    }
                    // And it is out of the picture before it is taken out of the sky.
                    let gone = flight.flown(flight.half + flight.away);
                    assert!(
                        gone >= art.0 * 0.5 + aside,
                        "{art:?} {w} {length} s: {gone}"
                    );
                    // Two banners are far enough apart in time to be alone in the sky.
                    assert!(flight.away * 2.0 < TOWED_EVERY, "{}", flight.away);
                }
            }
        }
    }

    #[test]
    fn longer_lines_are_towed_by_slower_craft_without_a_jump() {
        let art = (481.0, 271.0);
        for (length, craft) in [
            (2.0, Craft::Liner),
            (5.0, Craft::Propeller),
            (7.0, Craft::Airship),
        ] {
            let flight = Flight::new(length, (110, EM + 8), art);
            assert_eq!(flight.craft, craft, "{length} s");
            let at = |n: i32| flight.flown(n as f32 / 60.0);
            for n in -540..540 {
                let (step, next) = (at(n + 1) - at(n), at(n + 2) - at(n + 1));
                assert!(step > 0.0 && step <= craft.cruise() / 60.0 + 1e-3);
                assert!((next - step).abs() < 0.05, "frame {n}: {step} then {next}");
            }
        }
    }

    #[test]
    fn a_roof_keeps_its_shade_as_the_camera_moves() {
        for (style, run) in [
            (LyricStyle::Projected, Run::Down),
            (LyricStyle::Projected, Run::Up),
            (LyricStyle::Standing, Run::Down),
        ] {
            let mut lines = set(vec![line(2.0, 6.0, "夜空星光")]);
            lines[0].site = Some(Site {
                corner: (0, 0),
                run,
                cells: Vec::new(),
                on_road: false,
            });
            let drawn = |(x, y): (i32, i32)| {
                let below = Below {
                    origin: (x, y),
                    built: &|ax, ay| (ax + x + 2 * (ay + y)) % 7 < 3,
                    night: 1.0,
                };
                tile(&lines[0], 0, style, 6.0, &below).unwrap().rgba
            };
            let first = drawn((0, 0));
            for n in 1..200 {
                assert!(drawn((-n / 2, -n)) == first, "{style:?}: step {n}");
            }
        }
    }

    #[test]
    fn a_line_set_twice_keeps_the_time_of_its_blanks() {
        let text = "眠れない 午前二時 全てが 急速に変わる";
        let glyphs = text.chars().map(|c| (c, glyph(c).or(glyph('、')).unwrap()));
        // No time of its own for the second half: its parts get theirs when they are set.
        let timed = glyphs.enumerate().map(|(n, (c, g))| {
            let sung = if n < 9 { 2.0 + n as f32 * 0.1 } else { 2.9 };
            (c, g, sung, None)
        });
        let wide = Fit {
            row: 4 * EM + 1,
            rows: 1,
            towed: 0,
        };
        let again = |lines: &[Line]| -> Vec<Timed> {
            let rows = lines.iter().flat_map(|l| &l.rows);
            rows.flat_map(|r| r.text.clone()).collect()
        };
        let once = again(&lit(&timed.collect::<Vec<_>>(), 2.0, 9.0, wide));
        let twice = again(&lit(
            &once,
            2.0,
            9.0,
            Fit {
                row: 2 * EM + 1,
                ..wide
            },
        ));
        for text in [once, twice] {
            assert!(text.iter().any(|t| t.0 == ' '));
            for pair in text.windows(2) {
                let [(a, _, from, _), (b, _, to, _)] = pair else {
                    unreachable!()
                };
                assert!(from <= to, "{a} {from} then {b} {to}");
            }
        }
    }

    #[test]
    fn projected_strokes_have_one_colour_and_hide_the_ground() {
        let mut lines = set(vec![line(2.0, 6.0, "眠れない")]);
        lines[0].site = Some(Site {
            corner: (0, 0),
            run: Run::Up,
            cells: Vec::new(),
            on_road: false,
        });
        for night in [0.0, 1.0] {
            let below = Below {
                origin: (-40, -40),
                built: &|_, _| false,
                night,
            };
            // Before the line is sung, when all of it shows, and once it is sung.
            for now in [1.99, 6.0] {
                let tile = tile(&lines[0], 0, LyricStyle::Projected, now, &below).unwrap();
                let texels: &[[u8; 4]] = tile.rgba.as_chunks().0;
                let strokes: HashSet<_> = texels.iter().filter(|t| t[3] == 255).collect();
                assert_eq!(strokes.len(), 1, "{night} {now}: {strokes:?}");
                let shade = texels.iter().map(|t| t[3]).filter(|&a| a < 255).max();
                assert!(shade.unwrap() as f32 <= SHADOW * 255.0 + 1.0);
            }
        }
    }

    #[test]
    fn projected_letters_show_on_snow_and_on_a_street_before_they_are_sung() {
        let mut lines = set(vec![line(2.0, 6.0, "眠れない")]);
        lines[0].site = Some(Site {
            corner: (0, 0),
            run: Run::Up,
            cells: Vec::new(),
            on_road: false,
        });
        let below = Below {
            origin: (-40, -40),
            built: &|_, _| false,
            night: 0.0,
        };
        let tile = tile(&lines[0], 0, LyricStyle::Projected, 1.99, &below).unwrap();
        let texels: &[[u8; 4]] = tile.rgba.as_chunks().0;
        let stroke = texels.iter().find(|t| t[3] == 255).unwrap();
        let of_255 = |rgb: [u8; 3]| {
            0.3 * f32::from(rgb[0]) + 0.59 * f32::from(rgb[1]) + 0.11 * f32::from(rgb[2])
        };
        let level = of_255([stroke[0], stroke[1], stroke[2]]);
        assert!((150.0..210.0).contains(&level), "{level}");
        // The shadow falls on one side only: to the lower right in the art.
        let (w, solid) = (tile.width, |t: &[u8; 4]| t[3] == 255);
        let shadow = |t: &[u8; 4]| t[3] > 0 && t[3] < 255;
        let [a, b, c, d] = tile.into;
        let side = |x: f32, y: f32| {
            let (dx, dy) = ((a * x + b * y) * FINE as f32, (c * x + d * y) * FINE as f32);
            let at = |n: usize| {
                let x = (n % w) as i32 + dx.round() as i32;
                let y = (n / w) as i32 + dy.round() as i32;
                &texels[y as usize * w + x as usize]
            };
            (0..texels.len())
                .filter(|&n| solid(&texels[n]) && shadow(at(n)))
                .count()
        };
        let (right, left) = (side(0.9, -1.0), side(-0.9, 1.0));
        assert!(right > 4 * left, "{right} and {left}");
    }

    #[test]
    fn letters_stay_readable_over_buildings_and_roads() {
        let mut lines = set(vec![line(2.0, 6.0, "眠れない")]);
        lines[0].site = Some(Site {
            corner: (0, 0),
            run: Run::Up,
            cells: Vec::new(),
            on_road: false,
        });
        fn texels(rgba: &[u8]) -> &[[u8; 4]] {
            rgba.as_chunks().0
        }
        let drawn = |lines: &[Line], style, night, built: bool| {
            let below = Below {
                origin: (-40, -40),
                built: &|_, _| built,
                night,
            };
            tile(&lines[0], 0, style, 6.0, &below).unwrap().rgba
        };
        let mut across = set(vec![line(2.0, 6.0, "眠れない")]);
        across[0].site = Some(Site {
            corner: (0, 0),
            run: Run::Up,
            cells: Vec::new(),
            on_road: true,
        });
        for style in [LyricStyle::Projected, LyricStyle::Standing] {
            for night in [0.0, 1.0] {
                let (ground, wall) = (
                    drawn(&lines, style, night, false),
                    drawn(&lines, style, night, true),
                );
                assert_eq!(ground.len(), wall.len());
                let shaded = (texels(&ground).iter().zip(texels(&wall)))
                    .filter(|(g, w)| w[3] > g[3])
                    .count();
                let projected = style == LyricStyle::Projected;
                if projected && night == 0.0 {
                    // By day their own shadow is enough everywhere.
                    assert!(ground == wall);
                } else {
                    assert!(shaded > 0, "{style:?} at {night} has no shade on a wall");
                }
                let lit = |rgba| texels(rgba).iter().filter(|t| t[0] > 180).count();
                assert!(lit(&wall) > 0, "{style:?} at {night} is dark on a wall");
                assert!(lit(&wall) >= lit(&ground));
                // Standing letters over a road have the same shade as over a wall. The ground is dark
                // enough for the light of the others.
                if projected && night > 0.0 {
                    let solid = lines[0].rows.iter().flat_map(|r| &r.letters);
                    let solid: usize = solid.map(|l| l.glyph.pixels().count()).sum();
                    let shown = texels(&ground).iter().filter(|t| t[3] > 0).count();
                    assert_eq!(shown, solid * FINE * FINE);
                }
                let road = drawn(&across, style, night, false);
                assert!(road == if projected { &ground } else { &wall }[..]);
            }
        }
    }

    #[test]
    fn tiles_lie_above_the_art_in_one_surface() {
        let tile = |width: usize, height: usize, shade: u8| Tile {
            at: [3.0, 4.0],
            into: [1.0, 0.0, 0.0, 1.0],
            width,
            height,
            rgba: vec![shade; width * height * 4],
        };
        let surface = CpuSurface {
            width: 8,
            height: 4,
            rgba: vec![9; 8 * 4 * 4],
        };
        let mut state = vec![0.0f32; 7];
        let surface = attach(surface, &[], &mut state);
        assert_eq!((surface.width, surface.height, state.len()), (8, 4, 7));
        let surface = attach(surface, &[tile(4, 2, 50), tile(10, 3, 70)], &mut state);
        let (w, h) = (surface.width as usize, surface.height as usize);
        assert!(w >= 10 && h >= 4 + 2 + 3);
        assert_eq!(surface.rgba.len(), w * h * 4);
        let tail = &state[state.len() - 24..];
        assert_eq!(
            state[state.len() - 29..][..5],
            [2.0, w as f32, h as f32, FINE as f32, MARGIN as f32]
        );
        assert!((state.len() - 24).is_multiple_of(4));
        let at = |x: usize, y: usize| surface.rgba[(y * w + x) * 4];
        assert_eq!(at(7, 3), 9);
        for (t, (width, shade)) in tail.chunks(12).zip([(4, 50), (10, 70)]) {
            assert_eq!(t[..8], [3.0, 4.0, width as f32, t[3], 1.0, 0.0, 0.0, 1.0]);
            assert_eq!(at(width - 1, t[8] as usize), shade);
        }
    }
}
