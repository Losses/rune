//! The song's lyrics as part of the city: each line gets a place along a street ahead of the build
//! front, where it is projected on the ground or stands as letters, and lights up as it is sung.
//! What would be built over it waits until the line is over. Now and then a line that the song
//! repeats is towed by a plane instead.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::lyrics::{LINE_LETTERS, LyricLine, LyricStyle, SONG_LINES, SongLyrics};
use crate::scene::rv::CpuSurface;

use super::palette::*;
use super::schedule::{SkyKind, SkyObj, Timeline};
use super::world::{A_RAIL, CAT_NONE, CellData, K_ROAD, K_WATER, LayoutCache};

/// Height of the font. A row of letters is as deep on the ground as a cell, and twelve font pixels
/// are as long as one.
const EM: i32 = 12;
/// Fewest and most cells in the longest row.
const ROW_CELLS: (i32, i32) = (4, 8);
/// Most rows of a line at a time; a longer line comes in parts.
const MAX_ROWS: usize = 2;
/// From one row of standing letters to the next.
const STANDING_PITCH: i32 = EM + 2;
/// Art pixels a font pixel of a standing letter is tall.
const STANDING_RISE: f32 = 1.2;
/// Shorter than this, a line shares its place with its neighbour.
const SHORT: f32 = 1.6;
/// Longest a line stays lit without another.
const LONGEST: f32 = 7.0;
/// What lands sooner than this can be seen on its way down.
const LANDS: f32 = 0.8;
/// A line gets its place this long before it is sung: before anything stands there, and once the
/// build front is known.
const AHEAD: f32 = 9.0;
/// Longest line a plane tows, and the least time between two of them.
const TOWED_ROW: i32 = 12 * EM;
const TOWED_EVERY: f32 = 20.0;
/// Most lines drawn at a time.
const MAX_TILES: usize = 4;
/// Texels per font pixel, and font pixels around the letters, of a line's tile.
const FINE: usize = 3;
const MARGIN: i32 = 7;
/// A cell and the four beside it.
const BESIDE: [(i32, i32); 5] = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];
/// How far the glow reaches, in font pixels.
const GLOW: i32 = 3;
/// How dark it is right around letters that lie over a building or a tree.
const COVERED: f32 = 0.8;

// ---- The font ----

/// Fusion Pixel Font 12px, packed by `font/pack.py`.
static FONT: &[u8] = include_bytes!("font/fusion-pixel-12px-ja.bin");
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

fn font_u32(at: usize) -> usize {
    u32::from_le_bytes([FONT[at], FONT[at + 1], FONT[at + 2], FONT[at + 3]]) as usize
}

fn glyph(c: char) -> Option<Glyph> {
    let count = font_u32(0);
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if font_u32(4 + mid * ENTRY) < c as usize {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let at = 4 + lo * ENTRY;
    if lo == count || font_u32(at) != c as usize {
        return None;
    }
    let bits = 4 + count * ENTRY + font_u32(at + 4);
    let [advance, width, height, place] = [8, 9, 10, 11].map(|n| i32::from(FONT[at + n]));
    let bytes = (width as usize).div_ceil(8) * height as usize;
    Some(Glyph {
        advance,
        width,
        height,
        left: place >> 4,
        low: place & 15,
        bits: &FONT[bits..bits + bytes],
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
}

struct Line {
    start: f32,
    end: f32,
    rows: Vec<Row>,
    towed: bool,
    site: Option<Site>,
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

/// A character of the font, and when it is sung.
type Timed = (char, Glyph, f32);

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
        '\u{3400}'..='\u{9fff}' => Kind::Kanji,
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
    if "ぁぃぅぇぉっゃゅょァィゥェォッャュョー、。，」』）,.)!?！？…".contains(b)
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

fn width(text: &[Timed]) -> i32 {
    text.iter().map(|(_, g, _)| g.advance).sum()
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
    towed: i32,
}

impl Fit {
    /// For art of `(width, height)` pixels. A cell is 16 of them across, and so far the second row
    /// is shifted. A banner flies on and up while its line is sung, a pixel for every two, so it
    /// has less room. Both go in steps, since the lines are set anew when they change.
    fn of((width, height): (usize, usize)) -> Self {
        let [width, height] = [width, height].map(|n| i32::try_from(n.min(1 << 16)).unwrap_or(0));
        let towed = (width - 100).min(2 * height - 158).clamp(0, TOWED_ROW);
        let cells = ((width - 28) / 16 - 1).clamp(ROW_CELLS.0, ROW_CELLS.1);
        Self {
            row: cells * EM + 1,
            towed: towed / (2 * EM) * (2 * EM),
        }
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
            rows.push((set_row(row), before));
        }
        to = from;
    }
    rows.reverse();
    rows
}

/// The rows of a line, in the parts that are shown one after the other. What is in brackets, such
/// as a translation, does not share a part with the rest unless the whole line fits in one.
fn parts(text: &[Timed], longest: i32) -> Vec<Vec<Row>> {
    /// Shorter than this, brackets are a part of what is sung.
    const ASIDE: i32 = 4 * EM;
    let whole = break_rows(text, longest);
    if whole.len() <= MAX_ROWS {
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
    let mut out = Vec::new();
    for ends in cuts.windows(2).filter(|ends| ends[0] < ends[1]) {
        let mut rows = break_rows(&text[ends[0]..ends[1]], longest);
        while !rows.is_empty() {
            // As few parts as there can be, and the next one begins where that reads best.
            let after = rows.len().div_ceil(MAX_ROWS) - 1;
            let next = (1..=MAX_ROWS.min(rows.len()))
                .filter(|&n| rows.len() - n <= after * MAX_ROWS)
                .min_by_key(|&n| (rows.get(n).map_or(0, |r| r.1), MAX_ROWS - n))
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
        .map(|&(_, glyph, sung)| {
            let letter = Letter { x, glyph, sung };
            x += glyph.advance;
            letter
        })
        .collect();
    Row { letters, width: x }
}

/// The characters of `line` that the font has, each with the time it is sung. None when the font
/// lacks too many of its letters to read the line; other signs, such as emoji, can be left out.
fn timed(line: &LyricLine, end: f32) -> Option<Vec<Timed>> {
    let mut out: Vec<Timed> = Vec::new();
    let (mut had, mut lacked, mut left) = (0, 0, LINE_LETTERS);
    // Words that all begin together have no times of their own.
    let whole = line.words.windows(2).all(|w| w[0].start == w[1].start);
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
                Some(g) => out.push((c, g, 0.0)),
                None => lacked += usize::from(c.is_alphabetic()),
            }
            had += 1;
        }
        let to = word.end.clamp(word.start, end.max(word.start));
        sing_evenly(&mut out[first..], word.start, to);
    }
    if whole {
        // It is sung a little faster than its time allows.
        let long = (end - line.start - 0.3).max(0.5) * 0.92;
        sing_evenly(&mut out, line.start, line.start + long);
    }
    let mut last = line.start;
    for (.., sung) in &mut out {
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
fn pair_short(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for line in lines {
        match out.last_mut() {
            Some(last)
                if !last.towed
                    && !line.towed
                    && last.rows.len() + line.rows.len() <= MAX_ROWS
                    && last.end - last.start < SHORT
                    && line.end - line.start < SHORT
                    && line.start - last.end < 0.1 =>
            {
                last.end = line.end;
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
    for (_, g, sung) in text {
        *sung = from + (to - from) * x as f32 / total;
        x += g.advance;
    }
}

/// Cut a line that is sung for long where the singer pauses, so that no piece is lit for longer
/// than a line may be.
fn breaths(text: &[Timed]) -> Vec<&[Timed]> {
    let text = trim(text);
    let long = |t: &[Timed]| {
        t.last()
            .zip(t.first())
            .is_some_and(|(b, a)| b.2 - a.2 > LONGEST - 1.0)
    };
    if !long(text) {
        return vec![text];
    }
    // Not inside a word, unless that is all there is.
    let pause = |&n: &usize| (break_cost(text, n) < 90, text[n].2 - text[n - 1].2);
    let cut = (1..text.len()).max_by(|a, b| {
        let (a, b) = (pause(a), pause(b));
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    let (before, after) = text.split_at(cut.unwrap_or(text.len()));
    [breaths(before), breaths(after)].concat()
}

/// The parts of a line beside a street, each lit until the next one is sung.
fn lit(text: &[Timed], start: f32, end: f32, longest: i32) -> Vec<Line> {
    /// Less time than this is none: the words are not timed apart, or the next line begins before
    /// they are sung.
    const NONE: f32 = 0.3;
    let parts = breaths(text).into_iter().flat_map(|t| parts(t, longest));
    let mut parts: Vec<Vec<Row>> = parts.filter(|p| !p.is_empty()).collect();
    let sung = |part: &Vec<Row>| Some(part.first()?.letters.first()?.sung);
    // When each part begins, and when the last one ends.
    let mut at: Vec<f32> = parts.iter().filter_map(sung).chain([end]).collect();
    let untimed: Vec<bool> = at.windows(2).map(|t| t[1] - t[0] < NONE).collect();
    if untimed.first() == Some(&false) {
        at[0] = start.max(at[0] - 1.0);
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
        }
    }
    let line = |(rows, t): (Vec<Row>, &[f32])| Line {
        start: t[0],
        end: t[1].min(t[0] + LONGEST),
        rows,
        towed: false,
        site: None,
    };
    parts.into_iter().zip(at.windows(2)).map(line).collect()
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
    let mut lines = Vec::new();
    let mut towed_until = f32::MIN;
    for (n, line) in sung.iter().enumerate() {
        let next = sung.get(n + 1).map_or(f32::MAX, |l| l.start);
        // A line without an end is over when the next one begins. One with times of its own words
        // is lit for as long as they are sung.
        let words = line.words.iter().skip(1).map(|w| w.start);
        let longest = words.fold(line.start, f32::max) + LONGEST;
        let end = Some(line.end.min(next)).filter(|&end| end > line.start);
        let end = end.unwrap_or(next).min(longest);
        let Some(text) = timed(line, end).filter(|_| end > line.start) else {
            continue;
        };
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
                rows,
                towed,
                site: None,
            });
            continue;
        }
        lines.extend(lit(&text, start, end, fit.row));
    }
    pair_short(lines)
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
}

/// What a site must be like.
struct Want {
    around: (f32, f32),
    /// Cells under lines that are still lit, those beside them, and those the letters hide or are
    /// hidden from.
    taken: HashSet<(i32, i32)>,
    /// Nothing may have been built over it by this time.
    from: f32,
    /// The world pixels on the screen, away from its edges, for as long as the line is lit.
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

/// The site closest to `want.around` along a street, where no letter touches a road or rails.
/// `lengths` are those of the rows of cells the line covers, the closest to the viewer first.
/// Letters that are `tall` rise over what is behind them: they stand on the near side of a block,
/// where that is no street.
fn find_site(
    lengths: &[i32],
    tall: bool,
    want: &Want,
    timeline: &Timeline,
    layout: &LayoutCache,
) -> Site {
    #[derive(Clone, Copy)]
    struct Ground {
        road: bool,
        water: bool,
        built: bool,
        taken: bool,
        outside: bool,
    }
    let mut seen: HashMap<(i32, i32), Ground> = HashMap::new();
    let mut look = |cell: (i32, i32)| {
        *seen.entry(cell).or_insert_with(|| {
            let c = layout.get(cell.0, cell.1);
            let (x, y) = corner_at(cell);
            Ground {
                road: c.kind == K_ROAD || c.arch == A_RAIL,
                water: c.kind == K_WATER,
                built: over(cell, 12, layout).any(|a| timeline.schedule_cell(a).0 < want.from),
                taken: want.taken.contains(&cell),
                outside: x - 8.0 < want.x.0
                    || x + 8.0 > want.x.1
                    || y - 12.0 < want.y.0
                    || y - 4.0 > want.y.1,
            }
        })
    };
    let longest = lengths.iter().copied().max().unwrap_or(1);
    let deep = lengths.len() as i32;
    let cells = |run: Run, corner: (i32, i32)| {
        lengths
            .iter()
            .zip(0..)
            .flat_map(move |(&n, d)| (0..n).map(move |a| run.cell(corner, a, d)))
    };
    let mut best: Option<(f32, Run, (i32, i32))> = None;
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
                let mut bad = [0.0f32; 5];
                let mut all = 0.0f32;
                for cell in cells(run, corner) {
                    let g = look(cell);
                    let found = [g.road, g.built, g.taken, g.outside, g.water];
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
                let (kerb, behind) = if tall {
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
                let cost = some(bad[0], 5000.0, 4000.0)
                    + some(bad[1], 200.0, 1400.0)
                    + some(bad[2], 9000.0, 4000.0)
                    + some(bad[3], 900.0, 4000.0)
                    + some(bad[4], 0.0, 60.0)
                    + 1100.0 * (1.0 - kerb)
                    + 1500.0 * behind
                    + (cx - x).abs() * 0.5
                    + (cy - y).abs();
                if best.is_none_or(|b| cost < b.0) {
                    best = Some((cost, run, corner));
                }
            }
        }
    }
    let (_, run, corner) = best.unwrap_or((0.0, Run::Down, (0, 0)));
    Site {
        corner,
        run,
        cells: cells(run, corner).collect(),
    }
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
    /// Painter's depth of the art, a row of `width` after the other from the bottom: 1 is ground.
    pub depth: &'a [u16],
    pub width: usize,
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

/// Where the camera is at a time, and the size of the art.
pub struct View<X: Fn(f32) -> f32> {
    pub cam_x: X,
    pub art: (usize, usize),
}

impl CityLyrics {
    /// The lyrics of `song` for `art` of that width and height.
    pub fn new(song: Arc<SongLyrics>, art: (usize, usize)) -> Self {
        let fit = Fit::of(art);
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

    /// Whether these are the lyrics of `song`, set for `art` of that width and height.
    pub fn is_of(&self, song: &Arc<SongLyrics>, art: (usize, usize)) -> bool {
        Arc::ptr_eq(&self.song, song) && self.fit == Fit::of(art)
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
        let cells = line.site.iter().flat_map(|site| &site.cells);
        cells
            .flat_map(|&c| over(c, 5, layout))
            .filter(|a| self.held(a, timeline.schedule_cell(a).0) >= now + LANDS)
            .map(|a| (anchor_of(a), line.end + 0.3 + (a.seed % 16) as f32 * 0.07))
            .collect()
    }

    /// Give the next line that comes soon a site. One a frame: a site takes some looking.
    pub fn place(
        &mut self,
        now: f32,
        timeline: &Timeline,
        layout: &LayoutCache,
        view: &View<impl Fn(f32) -> f32>,
    ) {
        let next = self
            .lines
            .iter()
            .position(|l| !l.towed && l.site.is_none() && l.end > now && l.start - now <= AHEAD);
        let Some(n) = next else { return };
        let line = &self.lines[n];
        let mid = line.start * 0.45 + line.end * 0.55;
        // Not every line in the middle.
        let side = if n % 2 == 0 { 26.0 } else { -26.0 };
        let cam_x = &view.cam_x;
        let front = |t: f32| 8.0 * timeline.q_ahead(t);
        let (on, off) = (line.start - 0.6, line.end);
        let (half_w, half_h) = (view.art.0 as f32 * 0.5, view.art.1 as f32 * 0.5);
        // Two rows of standing letters hide the ground of two cells behind them.
        let rise = match self.song.style {
            LyricStyle::Projected => 1,
            LyricStyle::Standing => MAX_ROWS as i32,
        };
        let old = self.lines[..n].iter().rev().take(6);
        let taken = old
            .filter(|l| l.end + 1.2 > line.start - 1.2)
            .filter_map(|l| l.site.as_ref())
            .flat_map(|s| s.cells.iter())
            .flat_map(|c| BESIDE.map(|d| (c.0 + d.0, c.1 + d.1)))
            .flat_map(|c| (-rise..=rise).map(move |d| (c.0 + d, c.1 + d)))
            .collect();
        let want = Want {
            around: (cam_x(mid) + side, front(mid) + half_h * 0.35),
            taken,
            from: now + LANDS,
            x: (
                cam_x(on).max(cam_x(off)) - half_w + 14.0,
                cam_x(on).min(cam_x(off)) + half_w - 14.0,
            ),
            y: (front(off) - half_h * 0.66, front(on) + half_h * 0.68),
        };
        let cells = |r: &Row| ((r.width - 1).max(1) as u32).div_ceil(EM as u32) as i32;
        let lengths: Vec<i32> = match self.song.style {
            LyricStyle::Projected => line.rows.iter().rev().map(cells).collect(),
            LyricStyle::Standing => vec![line.rows.iter().map(cells).max().unwrap_or(1)],
        };
        let site = find_site(
            &lengths,
            self.song.style == LyricStyle::Standing,
            &want,
            timeline,
            layout,
        );
        self.lines[n].site = Some(site);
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
    let tint: [f32; 3] = match (dark, stands) {
        (true, _) => [
            [1.0, 0.86, 0.6],
            [0.5, 0.93, 1.0],
            [1.0, 0.62, 0.86],
            [0.78, 1.0, 0.7],
        ][n % 4],
        (false, true) => [
            [1.0, 0.5, 0.15],
            [0.1, 0.78, 1.0],
            [1.0, 0.42, 0.7],
            [0.45, 0.92, 0.3],
        ][n % 4],
        (false, false) => [1.0; 3],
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
            let rgb = if stands {
                let plain = if dark {
                    [0.5, 0.54, 0.68]
                } else {
                    [0.97, 0.96, 0.93]
                };
                // Sung letters are lit from within.
                let lit = tint.map(|c| if dark { c * 0.8 + 0.2 } else { c } + 0.35 * flash);
                [0, 1, 2].map(|c| plain[c] + (lit[c] - plain[c]) * sung)
            } else {
                let level = 0.4 + 0.6 * sung + 0.25 * flash;
                tint.map(|c| (c + 0.35 * flash) * level * solid)
            };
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
    let set_back = if stands { 3.0 } else { 0.0 };
    let (x, y) = corner_at(site.corner);
    let at = [
        x - below.origin.0 as f32 + across[0] * set_back,
        y - below.origin.1 as f32 + across[1] * set_back,
    ];
    let det = along[0] * up[1] - along[1] * up[0];
    let into = [up[1] / det, -up[0] / det, -along[1] / det, along[0] / det];

    let glow = blur(&lights, w, h);
    let shapes: Vec<Light> = (lights.iter())
        .map(|l| Light {
            rgb: [l.solid; 3],
            solid: l.solid,
        })
        .collect();
    let around = blur(&shapes, w, h);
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
            let halo = between(&glow, w, h, fx - 0.5, fy - 0.5);
            let l = light(fx as i32, fy as i32);
            // Behind a standing letter is its side, away from the viewer.
            let side = stands && l.solid < 0.01 && {
                (1..=3).any(|k| {
                    let (dx, dy) = (across[0] * k as f32 * 0.6, across[1] * k as f32 * 0.6);
                    let (gx, gy) = (
                        fx - into[0] * dx - into[1] * dy,
                        fy - into[2] * dx - into[3] * dy,
                    );
                    light(gx.floor() as i32, gy.floor() as i32).solid > 0.5
                })
            };
            if l.solid < 0.01 && !side && halo.iter().all(|&c| c < 0.004) {
                rgba.extend([0; 4]);
                continue;
            }
            let (gx, gh) = (fx - MARGIN as f32, fy - MARGIN as f32);
            let ax = (at[0] + along[0] * gx + up[0] * gh).floor() as i32;
            let ay = (at[1] + along[1] * gx + up[1] * gh).floor() as i32;
            let depth = (ax >= 0 && ay >= 0 && (ax as usize) < below.width)
                .then(|| {
                    below
                        .depth
                        .get(ay as usize * below.width + ax as usize)
                        .copied()
                })
                .flatten()
                .unwrap_or(1);
            let glowing = halo[0].max(halo[1]).max(halo[2]).min(1.0);
            // Lit windows and bright walls would run into the strokes.
            let aura = if depth == 1 {
                0.0
            } else {
                let near = between(&around, w, h, fx - 0.5, fy - 0.5)[0];
                let most = if dark { COVERED } else { COVERED * 0.6 };
                most * (near * 3.0).min(1.0)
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
                let core = l.rgb.map(|c| c.min(1.4));
                if dark {
                    // Darker right beside the strokes, so that they stay apart.
                    let c = [0, 1, 2].map(|c| core[c] * 0.88 + halo[c] * 0.16);
                    [c[0], c[1], c[2], aura.max(0.35 * glowing)]
                } else {
                    let shade = core[0].min(1.0);
                    if depth == 1 {
                        // By day the letters are shade, like a cloud's.
                        [0.0, 0.03 * shade, 0.11 * shade, 0.8 * shade]
                    } else {
                        // Walls and trees are too dark for that.
                        let lit = 0.92 * shade;
                        [lit, lit, 0.97 * lit, aura.max(lit)]
                    }
                }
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
    use super::*;
    use crate::lyrics::LyricWord;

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
        for n in 0..font_u32(0) {
            let c = char::from_u32(font_u32(4 + n * ENTRY) as u32).unwrap();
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
        let lines = set(vec![worded(1.0, 17.0, &words)]);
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
                assert!(
                    lit > least - 0.001 && lit <= LONGEST + 0.001,
                    "{case}: {lit}"
                );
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
        let all: Vec<Timed> = words.chars().map(|c| (c, glyph(c).unwrap(), 0.0)).collect();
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
        for (width, cells) in [(481, 8), (136, 5), (96, 4)] {
            let song = SongLyrics {
                style: LyricStyle::Projected,
                lines: (0..9)
                    .map(|n| line(n as f32 * 30.0, n as f32 * 30.0 + 5.0, text))
                    .collect(),
            };
            let lines = set_lines(&song, Fit::of((width, 271)));
            let widest = lines.iter().flat_map(|l| &l.rows).map(|r| r.width).max();
            assert!(widest.unwrap() <= cells * EM + 1);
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
            });
        }
        let below = Below {
            origin: (0, 0),
            width: 1,
            depth: &[1],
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
    fn letters_stay_readable_over_buildings() {
        let mut lines = set(vec![line(2.0, 6.0, "眠れない")]);
        lines[0].site = Some(Site {
            corner: (0, 0),
            run: Run::Up,
            cells: Vec::new(),
        });
        fn texels(rgba: &[u8]) -> &[[u8; 4]] {
            rgba.as_chunks().0
        }
        let drawn = |style, night, depth: u16| {
            let below = Below {
                origin: (-40, -40),
                width: 200,
                depth: &vec![depth; 200 * 200],
                night,
            };
            tile(&lines[0], 0, style, 6.0, &below).unwrap().rgba
        };
        for style in [LyricStyle::Projected, LyricStyle::Standing] {
            for night in [0.0, 1.0] {
                let (ground, wall) = (drawn(style, night, 1), drawn(style, night, 300));
                assert_eq!(ground.len(), wall.len());
                let shaded = (texels(&ground).iter().zip(texels(&wall)))
                    .filter(|(g, w)| w[3] > g[3])
                    .count();
                assert!(shaded > 0, "{style:?} at {night} has no shade on a wall");
                let lit = |rgba| texels(rgba).iter().filter(|t| t[0] > 180).count();
                assert!(lit(&wall) > 0, "{style:?} at {night} is dark on a wall");
                assert!(lit(&wall) >= lit(&ground));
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
