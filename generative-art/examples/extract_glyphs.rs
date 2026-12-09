//! Writes `src/lettering/glyphs.bin` from the source fonts, with exactly the glyphs that the
//! built-in words need, the printable ASCII characters the Latin fonts have, `♯` and `♭`.
//!
//! ```text
//! cargo run -p generative_art --example extract_glyphs -- \
//!     chinese=LINESeedTW_TTF_Eb.ttf japanese=LINESeedJP_TTF_Eb.ttf \
//!     japanese-bold=LINESeedJP_TTF_Bd.ttf korean=LINESeedKR-Bd.ttf \
//!     latin=LINESeedSans_He.ttf latin-bold=LINESeedSans_Bd.ttf
//! ```
//!
//! The fonts are LINE Seed, from <https://seed.line.me>: the TrueType files of LINE Seed TW
//! (version 1.4), LINE Seed JP (2024-11-05), LINE Seed Sans KR (2023-09-06) and LINE Seed Sans
//! (1.003, the Desktop folder). The Latin faces take `♯` and `♭` from LINE Seed JP of the same
//! weight, as LINE Seed Sans has neither. The file format is described in
//! `src/lettering/mod.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::PathBuf;

use generative_art::{Language, words};
use ttf_parser::{Face, OutlineBuilder};

const EM: u16 = 1000;
/// Points are stored in half font units: an on-curve point that TrueType leaves implied
/// between two control points lies halfway between them.
const STEPS_PER_UNIT: f32 = 2.0;
const ACCIDENTALS: [char; 2] = ['♯', '♭'];

/// The outline of one glyph as the file stores it.
#[derive(Default)]
struct Outline {
    verbs: Vec<u8>,
    points: Vec<(i32, i32)>,
    /// Coordinates that were not whole half units and had to be rounded.
    rounded: usize,
    /// Cubic curves, which TrueType outlines never have.
    cubic: bool,
}

impl Outline {
    fn point(&mut self, x: f32, y: f32) {
        let (x, y) = (x * STEPS_PER_UNIT, y * STEPS_PER_UNIT);
        if x.fract() != 0.0 || y.fract() != 0.0 {
            self.rounded += 1;
        }
        self.points.push((x.round() as i32, y.round() as i32));
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.verbs.push(0);
        self.point(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.verbs.push(1);
        self.point(x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.verbs.push(2);
        self.point(x1, y1);
        self.point(x, y);
    }

    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
        self.cubic = true;
    }

    fn close(&mut self) {
        self.verbs.push(3);
    }
}

fn varint(mut v: u32, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn zigzag(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

fn encode(o: &Outline, out: &mut Vec<u8>) {
    varint(o.verbs.len() as u32, out);
    for four in o.verbs.chunks(4) {
        out.push(
            four.iter()
                .enumerate()
                .fold(0, |byte, (i, v)| byte | v << (i * 2)),
        );
    }
    let mut prev = (0, 0);
    for &(x, y) in &o.points {
        varint(zigzag(x - prev.0), out);
        varint(zigzag(y - prev.1), out);
        prev = (x, y);
    }
}

/// One face of the output: which font draws each character. `optional` characters are left
/// out when their font has no glyph for them.
struct FaceSpec<'a> {
    name: &'a str,
    chars: Vec<(char, &'a str)>,
    optional: bool,
}

fn main() -> Result<(), String> {
    let mut paths = BTreeMap::new();
    for arg in env::args().skip(1) {
        let (key, path) = arg
            .split_once('=')
            .ok_or(format!("expected key=path, got {arg}"))?;
        paths.insert(key.to_owned(), PathBuf::from(path));
    }
    let mut fonts = BTreeMap::new();
    for key in [
        "chinese",
        "japanese",
        "japanese-bold",
        "korean",
        "latin",
        "latin-bold",
    ] {
        let path = paths.get(key).ok_or(format!("missing {key}=<font file>"))?;
        let data = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        fonts.insert(key, data);
    }

    let used = |language: Language| -> BTreeSet<char> {
        words()
            .iter()
            .flat_map(|w| w.text(language).chars())
            .filter(|c| !c.is_ascii())
            .collect()
    };
    let with = |set: BTreeSet<char>, font: &'static str| -> Vec<(char, &'static str)> {
        set.into_iter().map(|c| (c, font)).collect()
    };
    let latin = |font: &'static str, accidentals: &'static str| -> Vec<(char, &'static str)> {
        let mut chars: Vec<(char, &str)> = (' '..='~').map(|c| (c, font)).collect();
        chars.extend(ACCIDENTALS.map(|c| (c, accidentals)));
        chars.sort_unstable();
        chars
    };
    let required =
        |c: char| !c.is_ascii() || c.is_ascii_alphanumeric() || " &-#+.,:/()'!?%".contains(c);
    // the order of the faces in the file
    let faces = [
        FaceSpec {
            name: "chinese",
            chars: with(used(Language::Chinese), "chinese"),
            optional: false,
        },
        FaceSpec {
            name: "japanese",
            chars: with(used(Language::Japanese), "japanese"),
            optional: false,
        },
        FaceSpec {
            name: "korean",
            chars: with(used(Language::Korean), "korean"),
            optional: false,
        },
        FaceSpec {
            name: "latin",
            chars: latin("latin", "japanese"),
            optional: true,
        },
        FaceSpec {
            name: "latin bold",
            chars: latin("latin-bold", "japanese-bold"),
            optional: true,
        },
    ];

    let mut parsed = BTreeMap::new();
    for (key, data) in &fonts {
        let face = Face::parse(data, 0).map_err(|e| format!("{key}: {e}"))?;
        if face.units_per_em() != EM {
            return Err(format!(
                "{key}: {} units to the em, expected {EM}",
                face.units_per_em()
            ));
        }
        parsed.insert(*key, face);
    }

    let mut head = b"GAGL".to_vec();
    head.push(1);
    head.push(faces.len() as u8);
    let mut outlines = Vec::new();
    let mut rounded = 0;
    for spec in &faces {
        let mut chars = Vec::new();
        let mut skipped = String::new();
        for &(ch, key) in &spec.chars {
            match parsed[key].glyph_index(ch) {
                Some(id) => chars.push((ch, key, id)),
                None if spec.optional && !required(ch) => skipped.push(ch),
                None => return Err(format!("{key} has no glyph for {ch:?}")),
            }
        }
        head.extend((chars.len() as u16).to_le_bytes());
        for &(ch, key, id) in &chars {
            let font = &parsed[key];
            let advance = font.glyph_hor_advance(id).unwrap_or(0);
            let mut o = Outline::default();
            // a space has no outline, only an advance
            font.outline_glyph(id, &mut o);
            if o.cubic {
                return Err(format!("{key} draws {ch:?} with cubic curves"));
            }
            rounded += o.rounded;
            head.extend(u32::from(ch).to_le_bytes());
            head.extend(advance.to_le_bytes());
            head.extend((outlines.len() as u32).to_le_bytes());
            encode(&o, &mut outlines);
        }
        if skipped.is_empty() {
            println!("{}: {} glyphs", spec.name, chars.len());
        } else {
            println!("{}: {} glyphs, none for {skipped}", spec.name, chars.len());
        }
    }
    head.extend((outlines.len() as u32).to_le_bytes());
    head.extend(outlines);
    if rounded > 0 {
        println!("{rounded} coordinates were rounded to whole half units");
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/lettering/glyphs.bin");
    fs::write(&out, &head).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("{} bytes written to {}", head.len(), out.display());
    Ok(())
}
