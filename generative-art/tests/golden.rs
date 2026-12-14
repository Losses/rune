//! Renders every style with the drawing parameters of all thirteen stations and compares each
//! cover with its recorded reference, so any change to how a style draws shows up as a failing
//! case.
//!
//! A cover is recorded at 128 pixels in three ways: a 16 by 16 thumbnail of the mean colour of
//! every 8 by 8 block, which catches changes of colour and composition; 256 single pixels, one
//! at a fixed place inside each block, which catch changes of fine structure such as stripes
//! moving; and its texture, the mean difference between neighbouring pixels, which catches
//! changes of grain and sharpness. Thumbnails and pixels sit in two images, one style per row
//! and one station per column, so they can be looked at. The limits tolerate the last-bit
//! differences between platform maths libraries.
//!
//! After an intended change to a style, record new references with
//!
//! ```text
//! GENERATIVE_ART_BLESS=1 cargo test -p generative_art --test golden
//! ```

use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;

use generative_art::{
    BigGlyph, Cover, Language, Lettering, Ramp, RampName, Style, render, seed_from_key, words,
};
use rayon::ThreadPoolBuilder;
use serde_json::Value;

const SIZE: usize = 128;
const BLOCK: usize = 8;
const THUMB: usize = SIZE / BLOCK;
const STATIONS: usize = 13;
/// Largest mean difference over a thumbnail, in 8-bit levels.
const THUMB_MEAN_LIMIT: f64 = 0.3;
/// A thumbnail channel further off than this counts as changed.
const THUMB_CHANNEL_LIMIT: u8 = 6;
/// Largest share of changed thumbnail channels.
const THUMB_CHANGED_LIMIT: f64 = 0.02;
/// A single pixel further off than this counts as changed.
const PIXEL_LIMIT: u8 = 24;
/// Largest share of changed single pixels.
const PIXEL_CHANGED_LIMIT: f64 = 0.015;
/// Largest relative change of the texture.
const TEXTURE_LIMIT: f64 = 0.03;
/// Largest mean difference, in 8-bit levels, between the thumbnails of a cover drawn at the
/// reference size and at twice that size. Covers drawn right stay below 4.
const SCALE_MEAN_LIMIT: f64 = 6.0;

fn data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join(name)
}

/// One cover to draw: its style tag and station, parameters, ramp and seed.
struct Case {
    key: String,
    style: Style,
    ramp: RampName,
    seed: u32,
}

/// Every style with every station, styles in name order and stations in name order.
fn cases() -> Vec<Case> {
    let text = fs::read_to_string(data("stations.json")).expect("read stations.json");
    let all: BTreeMap<String, BTreeMap<String, Value>> =
        serde_json::from_str(&text).expect("parse stations.json");
    let mut out = Vec::new();
    for (tag, stations) in all {
        assert_eq!(stations.len(), STATIONS, "{tag} needs every station");
        for (station, params) in stations {
            let style: Style =
                serde_json::from_value(params).unwrap_or_else(|e| panic!("{tag}/{station}: {e}"));
            let ramp: RampName = serde_json::from_value(Value::String(station.clone()))
                .unwrap_or_else(|e| panic!("{station}: {e}"));
            out.push(Case {
                seed: seed_from_key(&format!("{tag}/{station}/1")),
                key: format!("{tag}/{station}"),
                style,
                ramp,
            });
        }
    }
    out
}

fn draw(case: &Case, seed: u32, size: u32) -> Cover {
    render(&case.style, &Ramp::named(case.ramp), seed, size)
}

fn rgb(c: &Cover, x: usize, y: usize) -> [u8; 3] {
    let i = (y * c.width as usize + x) * 4;
    [c.rgba[i], c.rgba[i + 1], c.rgba[i + 2]]
}

/// The mean colour of every block, row by row, as RGB. A cover of any multiple of the
/// reference size gives a thumbnail of the same 16 by 16 blocks.
fn thumbnail(c: &Cover) -> Vec<u8> {
    let block = c.width as usize / THUMB;
    let mut out = Vec::with_capacity(THUMB * THUMB * 3);
    for ty in 0..THUMB {
        for tx in 0..THUMB {
            let mut sum = [0u32; 3];
            for y in ty * block..(ty + 1) * block {
                for x in tx * block..(tx + 1) * block {
                    for (s, v) in sum.iter_mut().zip(rgb(c, x, y)) {
                        *s += u32::from(v);
                    }
                }
            }
            let n = (block * block) as u32;
            out.extend(sum.map(|s| ((s + n / 2) / n) as u8));
        }
    }
    out
}

/// One pixel of every block, at a place that changes from block to block so that regular
/// patterns cannot hide between the samples, row by row, as RGB.
fn pixels(c: &Cover) -> Vec<u8> {
    let mut out = Vec::with_capacity(THUMB * THUMB * 3);
    for ty in 0..THUMB {
        for tx in 0..THUMB {
            let ox = (tx * 5 + ty * 3 + 1) % BLOCK;
            let oy = (tx * 3 + ty * 7 + 2) % BLOCK;
            out.extend(rgb(c, tx * BLOCK + ox, ty * BLOCK + oy));
        }
    }
    out
}

/// The mean absolute difference between horizontally and vertically neighbouring channels.
fn texture(c: &Cover) -> f64 {
    let mut sum = 0u64;
    for y in 0..SIZE - 1 {
        for x in 0..SIZE - 1 {
            let (p, r, d) = (rgb(c, x, y), rgb(c, x + 1, y), rgb(c, x, y + 1));
            for ch in 0..3 {
                sum += u64::from(p[ch].abs_diff(r[ch])) + u64::from(p[ch].abs_diff(d[ch]));
            }
        }
    }
    sum as f64 / ((SIZE - 1) * (SIZE - 1) * 6) as f64
}

/// Lays 16 by 16 RGB tiles out one station per column and writes them as a PNG.
fn write_atlas(name: &str, tiles: &[Vec<u8>]) {
    let (w, h) = (STATIONS * THUMB, tiles.len().div_ceil(STATIONS) * THUMB);
    let mut img = vec![0u8; w * h * 3];
    for (i, t) in tiles.iter().enumerate() {
        let (ox, oy) = (i % STATIONS * THUMB, i / STATIONS * THUMB);
        for y in 0..THUMB {
            let row = ((oy + y) * w + ox) * 3;
            img[row..row + THUMB * 3].copy_from_slice(&t[y * THUMB * 3..(y + 1) * THUMB * 3]);
        }
    }
    let file = BufWriter::new(File::create(data(name)).expect("create atlas"));
    let mut enc = png::Encoder::new(file, w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(&img))
        .expect("write atlas");
}

/// Reads the tiles back in the order they were written; tiles missing from the image are
/// left out.
fn read_atlas(name: &str, count: usize) -> Vec<Vec<u8>> {
    let file = BufReader::new(File::open(data(name)).expect("open atlas"));
    let mut dec = png::Decoder::new(file).read_info().expect("read atlas");
    let mut img = vec![0u8; dec.output_buffer_size()];
    let info = dec.next_frame(&mut img).expect("decode atlas");
    assert_eq!(info.color_type, png::ColorType::Rgb, "{name} must be RGB");
    let w = info.width as usize;
    let rows = info.height as usize / THUMB;
    (0..count.min(rows * STATIONS))
        .map(|i| {
            let (ox, oy) = (i % STATIONS * THUMB, i / STATIONS * THUMB);
            (0..THUMB)
                .flat_map(|y| {
                    let row = ((oy + y) * w + ox) * 3;
                    img[row..row + THUMB * 3].iter().copied()
                })
                .collect()
        })
        .collect()
}

/// The mean difference of two tiles and the share of channels further off than `limit`.
fn compare(a: &[u8], b: &[u8], limit: u8) -> (f64, f64) {
    let diffs: Vec<u8> = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).collect();
    let n = diffs.len() as f64;
    let mean = diffs.iter().map(|&d| f64::from(d)).sum::<f64>() / n;
    let changed = diffs.iter().filter(|&&d| d > limit).count() as f64 / n;
    (mean, changed)
}

#[test]
fn every_station_matches_its_reference() {
    let cases = cases();
    let covers: Vec<Cover> = cases.iter().map(|c| draw(c, c.seed, SIZE as u32)).collect();
    let thumbs: Vec<Vec<u8>> = covers.iter().map(thumbnail).collect();
    let samples: Vec<Vec<u8>> = covers.iter().map(pixels).collect();
    let textures: BTreeMap<String, f64> = cases
        .iter()
        .zip(&covers)
        .map(|(c, cover)| (c.key.clone(), (texture(cover) * 1000.0).round() / 1000.0))
        .collect();
    if env::var_os("GENERATIVE_ART_BLESS").is_some() {
        write_atlas("thumbnails.png", &thumbs);
        write_atlas("pixels.png", &samples);
        let text = serde_json::to_string_pretty(&textures).expect("encode textures");
        fs::write(data("textures.json"), text + "\n").expect("write textures.json");
        return;
    }
    let want_thumbs = read_atlas("thumbnails.png", cases.len());
    let want_samples = read_atlas("pixels.png", cases.len());
    let text = fs::read_to_string(data("textures.json")).expect("read textures.json");
    let want_textures: BTreeMap<String, f64> = serde_json::from_str(&text).expect("parse textures");
    let mut failures = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let key = &case.key;
        let (Some(old_thumb), Some(old_pixels), Some(&old_tex)) = (
            want_thumbs.get(i),
            want_samples.get(i),
            want_textures.get(key),
        ) else {
            failures.push(format!("{key}: no reference"));
            continue;
        };
        let (mean, blocks) = compare(&thumbs[i], old_thumb, THUMB_CHANNEL_LIMIT);
        let (_, pixels) = compare(&samples[i], old_pixels, PIXEL_LIMIT);
        let tex = textures[key];
        let tex_change = (tex - old_tex).abs() / old_tex.max(0.5);
        if mean > THUMB_MEAN_LIMIT
            || blocks > THUMB_CHANGED_LIMIT
            || pixels > PIXEL_CHANGED_LIMIT
            || tex_change > TEXTURE_LIMIT
        {
            failures.push(format!(
                "{key}: thumbnail off by {mean:.2} on average with {:.1}% of it changed, \
                 {:.1}% of single pixels changed, texture {old_tex:.3} became {tex:.3}",
                blocks * 100.0,
                pixels * 100.0
            ));
        }
    }
    if want_textures.len() != cases.len() {
        failures.push(format!(
            "{} references for {} covers",
            want_textures.len(),
            cases.len()
        ));
    }
    assert!(
        failures.is_empty(),
        "{} of {} covers changed:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

#[test]
fn the_same_inputs_give_the_same_cover() {
    for case in cases().iter().filter(|c| c.key.ends_with("/night")) {
        let a = draw(case, case.seed, 64);
        let b = draw(case, case.seed, 64);
        assert!(a.rgba == b.rgba, "{} differs between two renders", case.key);
    }
}

#[test]
fn the_number_of_threads_does_not_change_a_cover() {
    let pool = |n| {
        ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .expect("thread pool")
    };
    let (one, four) = (pool(1), pool(4));
    for case in &cases() {
        let a = one.install(|| draw(case, case.seed, 97));
        let b = four.install(|| draw(case, case.seed, 97));
        assert!(
            a.rgba == b.rgba,
            "{} differs between one and four threads",
            case.key
        );
    }
}

/// Four stations keep this quick in debug builds: two lively ones, a gentle one and a dark one.
#[test]
fn every_cover_looks_the_same_at_twice_the_size() {
    let picked = ["/energy", "/happy", "/soft", "/night"];
    let mut failures = Vec::new();
    for case in cases()
        .iter()
        .filter(|c| picked.iter().any(|p| c.key.ends_with(p)))
    {
        let small = thumbnail(&draw(case, case.seed, SIZE as u32));
        let large = thumbnail(&draw(case, case.seed, 2 * SIZE as u32));
        let (mean, _) = compare(&small, &large, 0);
        if mean > SCALE_MEAN_LIMIT {
            failures.push(format!(
                "{}: thumbnails off by {mean:.2} on average",
                case.key
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "covers that change with their size:\n{}",
        failures.join("\n")
    );
}

#[test]
fn another_seed_gives_another_cover() {
    for case in cases().iter().filter(|c| c.key.ends_with("/dusk")) {
        let a = draw(case, case.seed, 64);
        let b = draw(case, case.seed.wrapping_add(1), 64);
        assert!(a.rgba != b.rgba, "{} ignores its seed", case.key);
    }
}

#[test]
fn every_size_renders() {
    for case in cases().iter().filter(|c| c.key.ends_with("/energy")) {
        for size in [1, 2, 3, 7, 33] {
            let c = draw(case, case.seed, size);
            assert_eq!(c.rgba.len(), (size * size * 4) as usize, "{}", case.key);
            assert!(
                c.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
                "{} is not opaque",
                case.key
            );
        }
    }
}

/// Each parameter of a style set to zero, to values past its range and to an empty list in
/// turn, keeping the others at a station's values.
fn extremes(params: &Value) -> Vec<(String, Value)> {
    let Value::Object(fields) = params else {
        panic!("parameters must be an object");
    };
    let mut out = Vec::new();
    for (name, value) in fields {
        let tries: Vec<Value> = match value {
            Value::Bool(b) => vec![Value::Bool(!b)],
            Value::Number(n) if n.is_f64() => [0.0, -1.0, 4.0, 40.0].map(Value::from).to_vec(),
            Value::Number(_) => [0u64, 1, 4, 40].map(Value::from).to_vec(),
            Value::Array(items) => {
                let zeros = items.iter().map(|v| match v {
                    Value::Number(_) => Value::from(0.0),
                    Value::Object(o) => Value::Object(
                        o.iter()
                            .map(|(k, v)| {
                                (
                                    k.clone(),
                                    if v.is_number() {
                                        Value::from(0.0)
                                    } else {
                                        v.clone()
                                    },
                                )
                            })
                            .collect(),
                    ),
                    other => other.clone(),
                });
                vec![Value::Array(Vec::new()), Value::Array(zeros.collect())]
            }
            _ => Vec::new(),
        };
        for t in tries {
            let mut changed = fields.clone();
            changed.insert(name.clone(), t.clone());
            out.push((format!("{name} = {t}"), Value::Object(changed)));
        }
    }
    out
}

#[test]
fn parameters_out_of_range_still_render() {
    let text = fs::read_to_string(data("stations.json")).expect("read stations.json");
    let all: BTreeMap<String, BTreeMap<String, Value>> =
        serde_json::from_str(&text).expect("parse stations.json");
    let ramp = Ramp::named(RampName::Dusk);
    for (tag, stations) in &all {
        for (what, params) in extremes(&stations["dusk"]) {
            // a value the type cannot hold (an empty list for three widths) is refused while
            // reading the parameters, which is enough
            let Ok(style) = serde_json::from_value::<Style>(params) else {
                continue;
            };
            let c = render(&style, &ramp, 1, 24);
            assert_eq!(c.rgba.len(), 24 * 24 * 4, "{tag} with {what}");
        }
    }
}

#[test]
fn every_ramp_gives_its_own_colours() {
    let case = cases()
        .into_iter()
        .find(|c| c.key == "mesh_gradient/soft")
        .expect("mesh gradient case");
    let mut seen: Vec<(RampName, Vec<u8>)> = Vec::new();
    for name in RampName::ALL {
        let ramp = Ramp::named(name);
        let print = thumbnail(&render(&case.style, &ramp, case.seed, SIZE as u32));
        if let Some((other, _)) = seen.iter().find(|(_, p)| *p == print) {
            panic!("{name:?} draws the same colours as {other:?}");
        }
        seen.push((name, print));
    }
}

#[test]
fn every_word_is_lettered_in_every_language() {
    let ramp = Ramp::named(RampName::Night);
    let cover = |word: &str, language: Language| {
        let style = Style::BigGlyph(BigGlyph {
            lettering: Lettering::Word {
                word: word.to_owned(),
                language,
            },
            corner_number: String::new(),
            caption: String::new(),
        });
        render(&style, &ramp, 1, 48).rgba
    };
    // a word that is not on the list draws the cover without lettering
    let bare = cover("no such word", Language::English);
    let mut blank = Vec::new();
    for w in words() {
        for language in [
            Language::Chinese,
            Language::Japanese,
            Language::Korean,
            Language::English,
        ] {
            if cover(w.id, language) == bare {
                blank.push(format!("{} in {language:?}", w.id));
            }
        }
    }
    assert!(
        blank.is_empty(),
        "drawn without lettering: {}",
        blank.join(", ")
    );
}
