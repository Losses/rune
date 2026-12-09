//! Renders covers to PNG files from a JSON list of jobs.
//!
//! ```text
//! cargo run -p generative_art --release --example render -- jobs.json
//! ```
//!
//! Each job is an object with `style` (a [`Style`] with its parameters, tagged by `style`),
//! `ramp` (a built-in ramp name), `seed` (a number) or `seedKey` (a text key), `size` and `out`.

use std::env;
use std::fs::{self, File};
use std::io::BufWriter;
use std::time::Instant;

use generative_art::{Ramp, RampName, Style, render, seed_from_key};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    style: Style,
    ramp: RampName,
    seed: Option<u32>,
    seed_key: Option<String>,
    size: u32,
    out: String,
}

fn main() {
    let path = env::args().nth(1).expect("usage: render <jobs.json>");
    let jobs: Vec<Job> =
        serde_json::from_str(&fs::read_to_string(&path).expect("read jobs")).expect("parse jobs");
    for job in jobs {
        let seed = job
            .seed
            .or_else(|| job.seed_key.as_deref().map(seed_from_key))
            .unwrap_or(1);
        let t = Instant::now();
        let cover = render(&job.style, &Ramp::named(job.ramp), seed, job.size);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let file = BufWriter::new(File::create(&job.out).expect("create output"));
        let mut enc = png::Encoder::new(file, cover.width, cover.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .and_then(|mut w| w.write_image_data(&cover.rgba))
            .expect("write png");
        println!("{} {ms:.1} ms", job.out);
    }
}
