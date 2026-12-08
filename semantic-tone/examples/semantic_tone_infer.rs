//! Lightweight pure-Rust CLI for `RNST0001` Semantic Tone inference and Tone+Operator DSL parity checks.
//!
//! Usage:
//!   semantic_tone_infer --model <path.bin> --features <features.json> [--dsl "<expr>"] [--iters 200]

use std::env;
use std::fs;
use std::process;
use std::time::Instant;

use semantic_tone::{
    ChartFeatureInputs, SemanticToneStudentModel, TrackContext, assemble_semantic_tone_187,
    evaluate_dsl, parse_dsl, score_all_channels,
};

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut model_path: Option<String> = None;
    let mut features_path: Option<String> = None;
    let mut chart_path: Option<String> = None;
    let mut dsl_expr: Option<String> = None;
    let mut iters: usize = 200;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--model" => {
                i += 1;
                model_path = args.get(i).cloned();
            }
            "--features" => {
                i += 1;
                features_path = args.get(i).cloned();
            }
            "--chart" => {
                i += 1;
                chart_path = args.get(i).cloned();
            }
            "--dsl" => {
                i += 1;
                dsl_expr = args.get(i).cloned();
            }
            "--iters" => {
                i += 1;
                if let Some(s) = args.get(i) {
                    iters = s.parse().unwrap_or(200);
                }
            }
            _ => {}
        }
        i += 1;
    }

    let Some(model_path) = model_path else {
        eprintln!(
            "Usage: semantic_tone_infer --model <path.bin> --features <features.json> [--dsl <expr>] [--iters 200]"
        );
        process::exit(2);
    };
    let Some(features_path) = features_path else {
        eprintln!("Missing --features <features.json>");
        process::exit(2);
    };

    let model = SemanticToneStudentModel::load_from_file(&model_path, true).unwrap_or_else(|e| {
        eprintln!("Failed to load model: {e}");
        process::exit(1);
    });

    let raw_json = fs::read_to_string(&features_path).unwrap_or_else(|e| {
        eprintln!("Failed to read features file: {e}");
        process::exit(1);
    });

    let features = parse_f32_array_from_json(&raw_json).unwrap_or_else(|e| {
        eprintln!("Failed to parse feature vector JSON: {e}");
        process::exit(1);
    });

    // Warmup + timed benchmark
    let pred = model.predict(&features).unwrap_or_else(|e| {
        eprintln!("Inference failed: {e}");
        process::exit(1);
    });

    let bench_iters = iters.max(1);
    let t0 = Instant::now();
    for _ in 0..bench_iters {
        let _ = std::hint::black_box(model.predict(&features).unwrap());
    }
    let elapsed_us = t0.elapsed().as_secs_f64() * 1_000_000.0 / (bench_iters as f64);

    // Optional DSL evaluation using tones object in JSON (or model tones)
    let mut ctx = parse_tones_from_json(&raw_json);
    if ctx.tones.is_empty() && pred.tones.len() >= 6 {
        let names = [
            "valence",
            "arousal",
            "energy",
            "danceability",
            "acousticness",
            "instrumentalness",
        ];
        for (name, &val) in names.iter().zip(&pred.tones) {
            ctx.tones.insert((*name).to_owned(), val as f64);
        }
    }
    let dsl_score = dsl_expr.as_deref().map(|expr_str| {
        let ast = parse_dsl(expr_str).unwrap_or_else(|e| {
            eprintln!("DSL parse failed: {e}");
            process::exit(1);
        });
        evaluate_dsl(&ast, &ctx).unwrap_or_else(|e| {
            eprintln!("DSL eval failed: {e}");
            process::exit(1);
        })
    });
    let channel_dsl_scores = score_all_channels(&ctx).unwrap_or_default();
    let assembled_187 = chart_path.as_deref().map(|cp| {
        let c_json = fs::read_to_string(cp).unwrap_or_else(|e| {
            eprintln!("Failed to read chart JSON: {e}");
            process::exit(1);
        });
        assemble_from_chart_json(&c_json).unwrap_or_else(|e| {
            eprintln!("Failed to assemble 187-D features: {e}");
            process::exit(1);
        })
    });

    // Emit valid JSON
    print!("{{");
    print!("\"sha256\":\"{}\",", model.sha256);
    print!("\"latency_us\":{elapsed_us:.3},");
    print!("\"tones\":{},", fmt_f32_vec(&pred.tones));
    print!("\"channel_logits\":{},", fmt_f32_vec(&pred.channel_logits));
    print!("\"channel_probs\":{},", fmt_f32_vec(&pred.channel_probs));
    print!("\"all_tag_logits\":{},", fmt_f32_vec(&pred.all_tag_logits));
    print!("\"embedding\":{},", fmt_f32_vec(&pred.embedding));
    if let Some(ref vec187) = assembled_187 {
        print!("\"assembled_187\":{},", fmt_f32_vec(vec187));
    } else {
        print!("\"assembled_187\":null,");
    }
    if let Some(score) = dsl_score {
        print!("\"dsl_score\":{score:.9},");
    } else {
        print!("\"dsl_score\":null,");
    }
    let mut ch_items: Vec<(&str, f64)> = channel_dsl_scores.into_iter().collect();
    ch_items.sort_by_key(|(k, _)| *k);
    print!("\"dsl_channels\":{{");
    for (idx, (slug, val)) in ch_items.iter().enumerate() {
        if idx > 0 {
            print!(",");
        }
        print!("\"{slug}\":{val:.9}");
    }
    println!("}}}}");
}

fn assemble_from_chart_json(json: &str) -> Result<[f32; 187], String> {
    let rune_vec = parse_named_f64_array(json, "rune_61")?;
    if rune_vec.len() != 61 {
        return Err(format!("Expected 61 rune features, got {}", rune_vec.len()));
    }
    let mut rune_61 = [0.0f32; 61];
    for (i, &v) in rune_vec.iter().enumerate() {
        rune_61[i] = v as f32;
    }
    let bpm = parse_named_f64(json, "bpm")?;
    let bpm_confidence = parse_named_f64(json, "bpm_confidence")?;
    let feel_hz = parse_named_f64(json, "feel_hz")?;
    let energy_p = parse_named_f64_array(json, "energy_p")?;
    let energy_h = parse_named_f64_array(json, "energy_h")?;
    let share_low = parse_named_f64_array(json, "share_low")?;
    let share_mid = parse_named_f64_array(json, "share_mid")?;
    let share_high = parse_named_f64_array(json, "share_high")?;
    let loudness_db = parse_named_f64_array(json, "loudness_db")?;
    let centroid_hz = parse_named_f64_array(json, "centroid_hz")?;
    let flux = parse_named_f64_array(json, "flux")?;
    let onset_strength = parse_named_f64_array(json, "onset_strength")?;
    let raw_low = parse_named_f64_array(json, "raw_low")?;
    let raw_mid = parse_named_f64_array(json, "raw_mid")?;
    let raw_high = parse_named_f64_array(json, "raw_high")?;
    let raw_harmonic = parse_named_f64_array(json, "raw_harmonic")?;
    let chroma = parse_named_mat12(json, "chroma")?;
    let timbre = parse_named_mat12(json, "timbre")?;

    let inputs = ChartFeatureInputs {
        bpm,
        bpm_confidence,
        feel_hz,
        energy_p: &energy_p,
        energy_h: &energy_h,
        share_low: &share_low,
        share_mid: &share_mid,
        share_high: &share_high,
        loudness_db: &loudness_db,
        centroid_hz: &centroid_hz,
        flux: &flux,
        onset_strength: &onset_strength,
        raw_low: &raw_low,
        raw_mid: &raw_mid,
        raw_high: &raw_high,
        raw_harmonic: &raw_harmonic,
        chroma: &chroma,
        timbre: &timbre,
    };
    Ok(assemble_semantic_tone_187(&rune_61, &inputs))
}

fn parse_named_f64(json: &str, key: &str) -> Result<f64, String> {
    let needle = format!("\"{key}\"");
    let idx = json
        .find(&needle)
        .ok_or_else(|| format!("Missing key {key}"))?;
    let rest = &json[idx + needle.len()..];
    let colon = rest
        .find(':')
        .ok_or_else(|| format!("Missing ':' for {key}"))?;
    let val_str = rest[colon + 1..].trim_start();
    let end = val_str
        .find(|c: char| c == ',' || c == '}' || c.is_ascii_whitespace())
        .unwrap_or(val_str.len());
    val_str[..end]
        .parse::<f64>()
        .map_err(|e| format!("Invalid f64 for {key}: {e}"))
}

fn parse_named_f64_array(json: &str, key: &str) -> Result<Vec<f64>, String> {
    let needle = format!("\"{key}\"");
    let idx = json
        .find(&needle)
        .ok_or_else(|| format!("Missing key {key}"))?;
    let rest = &json[idx + needle.len()..];
    let start = rest
        .find('[')
        .ok_or_else(|| format!("Missing '[' for {key}"))?;
    let end = rest[start..]
        .find(']')
        .ok_or_else(|| format!("Missing ']' for {key}"))?
        + start;
    let body = &rest[start + 1..end];
    let mut vals = Vec::new();
    for part in body.split(',') {
        let t = part.trim();
        if t.is_empty() {
            continue;
        }
        vals.push(
            t.parse::<f64>()
                .map_err(|e| format!("Invalid float in {key}: {e}"))?,
        );
    }
    Ok(vals)
}

fn parse_named_mat12(json: &str, key: &str) -> Result<Vec<[f64; 12]>, String> {
    let needle = format!("\"{key}\"");
    let idx = json
        .find(&needle)
        .ok_or_else(|| format!("Missing key {key}"))?;
    let rest = &json[idx + needle.len()..];
    let outer_start = rest
        .find('[')
        .ok_or_else(|| format!("Missing '[' for {key}"))?;
    let bytes = rest.as_bytes();
    let mut depth = 0usize;
    let mut outer_end = None;
    for (pos, &b) in bytes.iter().enumerate().skip(outer_start) {
        match b {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    outer_end = Some(pos);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = outer_end.ok_or_else(|| format!("Unclosed matrix for {key}"))?;
    let inner = &rest[outer_start + 1..end];
    let mut rows = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel_open) = inner[cursor..].find('[') {
        let open = cursor + rel_open;
        let rel_close = inner[open..]
            .find(']')
            .ok_or_else(|| format!("Unclosed row in {key}"))?;
        let close = open + rel_close;
        let mut row = [0.0f64; 12];
        let mut col = 0usize;
        for part in inner[open + 1..close].split(',') {
            let t = part.trim();
            if t.is_empty() {
                continue;
            }
            if col < 12 {
                row[col] = t
                    .parse::<f64>()
                    .map_err(|e| format!("Invalid matrix float in {key}: {e}"))?;
            }
            col += 1;
        }
        if col == 12 {
            rows.push(row);
        }
        cursor = close + 1;
    }
    Ok(rows)
}

fn fmt_f32_vec(v: &[f32]) -> String {
    let mut s = String::with_capacity(v.len() * 12 + 2);
    s.push('[');
    for (i, &x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{x:.8}"));
    }
    s.push(']');
    s
}

fn parse_f32_array_from_json(json: &str) -> Result<Vec<f32>, String> {
    let slice = if let Some(idx) = json.find("\"features\"") {
        &json[idx..]
    } else {
        json
    };
    let start = slice.find('[').ok_or_else(|| "Missing '['".to_owned())?;
    let end = slice[start..]
        .find(']')
        .ok_or_else(|| "Missing ']'".to_owned())?
        + start;
    let body = &slice[start + 1..end];
    let mut vals = Vec::new();
    for part in body.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let v: f32 = trimmed
            .parse()
            .map_err(|e| format!("Invalid float '{trimmed}': {e}"))?;
        vals.push(v);
    }
    Ok(vals)
}

fn parse_tones_from_json(json: &str) -> TrackContext {
    let mut ctx = TrackContext::default();
    let Some(idx) = json.find("\"tones\"") else {
        return ctx;
    };
    let rest = &json[idx..];
    let Some(open) = rest.find('{') else {
        return ctx;
    };
    let Some(close_rel) = rest[open..].find('}') else {
        return ctx;
    };
    let body = &rest[open + 1..open + close_rel];
    for pair in body.split(',') {
        let Some((k_raw, v_raw)) = pair.split_once(':') else {
            continue;
        };
        let key = k_raw.trim().trim_matches('"').to_lowercase();
        if let Ok(val) = v_raw.trim().parse::<f64>() {
            ctx.tones.insert(key, val);
        }
    }
    ctx
}
