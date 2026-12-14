//! High-throughput, multi-threaded, resumable native-Rust V4 `285-D` batch feature exporter.
//!
//! Invokes the exact single-pass GUI DSP pipeline
//! (`database::actions::semantic_tone::extract_semantic_tone_v4_features_single_pass`)
//! to emit contiguous little-endian `f32` feature matrices (`features_285.f32`, shape `[N, 285]`)
//! and 1:1 row-aligned metadata JSONL (`bpm`, `bpm_confidence`, `feel_hz`, `key_id`, `duration`,
//! `status`, `error`).

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use database::actions::semantic_tone::extract_semantic_tone_v4_features_single_pass;
use fsio::FsIo;
use rayon::prelude::*;
use semantic_tone::sha256_hex;
use serde::{Deserialize, Serialize};

const FEATURE_DIM: usize = 285;
const ROW_BYTES: usize = FEATURE_DIM * std::mem::size_of::<f32>();
const DEFAULT_WINDOW_SIZE: usize = 1024;
const DEFAULT_OVERLAP_SIZE: usize = 512;
const DEFAULT_CHUNK_SIZE: usize = 256;

#[derive(Debug)]
struct Args {
    input: PathBuf,
    out_features: PathBuf,
    out_meta: PathBuf,
    threads: usize,
    chunk_size: usize,
    clip_start_sec: Option<f64>,
    clip_duration_sec: Option<f64>,
    resume: bool,
}

#[derive(Debug, Clone)]
struct InputRow {
    row_index: usize,
    track_id: String,
    audio_path: String,
    clip_start_sec: Option<f64>,
    clip_duration_sec: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OutputMetaRow {
    row_index: usize,
    track_id: String,
    audio_path: String,
    status: String,
    error: Option<String>,
    bpm: Option<f64>,
    bpm_confidence: Option<f64>,
    feel_hz: Option<f64>,
    key_id: Option<i32>,
    duration: Option<f64>,
    clip_start_sec: Option<f64>,
    clip_duration_sec: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    feature_sha256: Option<String>,
}

#[derive(Debug, Serialize)]
struct RunSummary {
    total: usize,
    ok: usize,
    skipped_resumed: usize,
    failed: usize,
    elapsed_sec: f64,
    tracks_per_sec: f64,
    out_features: String,
    out_meta: String,
}

fn print_usage() {
    eprintln!(
        "Usage: extract_semantic_tone_v4_batch \\\n\
         \x20 --input <manifest.jsonl> \\\n\
         \x20 --out-features <features_285.f32> \\\n\
         \x20 --out-meta <features_meta.jsonl> \\\n\
         \x20 [--threads <N>] \\\n\
         \x20 [--chunk-size <N>] \\\n\
         \x20 [--clip-start-sec <f64>] \\\n\
         \x20 [--clip-duration-sec <f64>] \\\n\
         \x20 [--resume]\n\n\
         Input JSONL: each non-empty line is a JSON object with `audio_path` (or `path`/`file_path`),\n\
         optional `track_id`, and optional per-row `clip_start_sec` / `clip_duration_sec`."
    );
}

fn parse_args() -> Result<Args> {
    let mut input: Option<PathBuf> = None;
    let mut out_features: Option<PathBuf> = None;
    let mut out_meta: Option<PathBuf> = None;
    let mut threads = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4);
    let mut chunk_size = DEFAULT_CHUNK_SIZE;
    let mut clip_start_sec: Option<f64> = None;
    let mut clip_duration_sec: Option<f64> = None;
    let mut resume = false;

    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                std::process::exit(0);
            }
            "--input" => {
                let v = it.next().context("missing value for --input")?;
                input = Some(PathBuf::from(v));
            }
            "--out-features" => {
                let v = it.next().context("missing value for --out-features")?;
                out_features = Some(PathBuf::from(v));
            }
            "--out-meta" => {
                let v = it.next().context("missing value for --out-meta")?;
                out_meta = Some(PathBuf::from(v));
            }
            "--threads" => {
                let v = it.next().context("missing value for --threads")?;
                threads = v.parse::<usize>().context("invalid --threads integer")?;
                ensure!(threads >= 1, "--threads must be >= 1");
            }
            "--chunk-size" => {
                let v = it.next().context("missing value for --chunk-size")?;
                chunk_size = v.parse::<usize>().context("invalid --chunk-size integer")?;
                ensure!(chunk_size >= 1, "--chunk-size must be >= 1");
            }
            "--clip-start-sec" => {
                let v = it.next().context("missing value for --clip-start-sec")?;
                let parsed = v.parse::<f64>().context("invalid --clip-start-sec float")?;
                ensure!(
                    parsed.is_finite() && parsed >= 0.0,
                    "--clip-start-sec must be finite and >= 0"
                );
                clip_start_sec = Some(parsed);
            }
            "--clip-duration-sec" => {
                let v = it.next().context("missing value for --clip-duration-sec")?;
                let parsed = v
                    .parse::<f64>()
                    .context("invalid --clip-duration-sec float")?;
                ensure!(
                    parsed.is_finite() && parsed > 0.0,
                    "--clip-duration-sec must be finite and > 0"
                );
                clip_duration_sec = Some(parsed);
            }
            "--resume" => {
                resume = true;
            }
            other => {
                print_usage();
                bail!("unknown argument: {other}");
            }
        }
    }

    Ok(Args {
        input: input.context("missing required --input <manifest.jsonl>")?,
        out_features: out_features.context("missing required --out-features <features_285.f32>")?,
        out_meta: out_meta.context("missing required --out-meta <features_meta.jsonl>")?,
        threads,
        chunk_size,
        clip_start_sec,
        clip_duration_sec,
        resume,
    })
}

fn load_input_jsonl(
    path: &Path,
    default_clip_start: Option<f64>,
    default_clip_duration: Option<f64>,
) -> Result<Vec<InputRow>> {
    let file = File::open(path)
        .with_context(|| format!("failed to open input JSONL {}", path.display()))?;
    let reader = BufReader::new(file);
    let mut rows = Vec::new();
    for (line_no, line_res) in reader.lines().enumerate() {
        let line = line_res.with_context(|| format!("failed reading line {}", line_no + 1))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: serde_json::Value = serde_json::from_str(trimmed)
            .with_context(|| format!("invalid JSON on line {}", line_no + 1))?;
        let obj = val
            .as_object()
            .with_context(|| format!("line {} must be a JSON object", line_no + 1))?;

        let audio_path = obj
            .get("audio_path")
            .or_else(|| obj.get("path"))
            .or_else(|| obj.get("file_path"))
            .and_then(|v| v.as_str())
            .with_context(|| {
                format!(
                    "line {} missing string field `audio_path` (or `path`/`file_path`)",
                    line_no + 1
                )
            })?
            .to_owned();

        let row_index = rows.len();
        let track_id = match obj.get("track_id") {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => row_index.to_string(),
        };
        let clip_start_sec = obj
            .get("clip_start_sec")
            .and_then(|v| v.as_f64())
            .or(default_clip_start);
        let clip_duration_sec = obj
            .get("clip_duration_sec")
            .and_then(|v| v.as_f64())
            .or(default_clip_duration);

        rows.push(InputRow {
            row_index,
            track_id,
            audio_path,
            clip_start_sec,
            clip_duration_sec,
        });
    }
    Ok(rows)
}

fn encode_row_f32_le(vec: &[f32; FEATURE_DIM]) -> [u8; ROW_BYTES] {
    let mut buf = [0u8; ROW_BYTES];
    for (i, &val) in vec.iter().enumerate() {
        let bytes = val.to_le_bytes();
        let off = i * 4;
        buf[off..off + 4].copy_from_slice(&bytes);
    }
    buf
}

fn read_row_bytes(file: &mut File, row_index: usize) -> Result<[u8; ROW_BYTES]> {
    let mut buf = [0u8; ROW_BYTES];
    let byte_offset = (row_index as u64) * (ROW_BYTES as u64);
    file.seek(SeekFrom::Start(byte_offset))?;
    file.read_exact(&mut buf)?;
    Ok(buf)
}

fn load_resumable_meta(
    meta_path: &Path,
    features_path: &Path,
    rows: &[InputRow],
) -> Result<HashMap<usize, OutputMetaRow>> {
    if !meta_path.exists() || !features_path.exists() {
        return Ok(HashMap::new());
    }
    let expected_bytes = (rows.len() as u64) * (ROW_BYTES as u64);
    let actual_bytes = fs::metadata(features_path)
        .with_context(|| format!("failed to stat {}", features_path.display()))?
        .len();
    if actual_bytes < expected_bytes {
        // Existing feature file does not cover all rows; start clean rather than risk misalignment.
        return Ok(HashMap::new());
    }

    let mut features_file = File::open(features_path).with_context(|| {
        format!(
            "failed to open existing features {}",
            features_path.display()
        )
    })?;
    let file = File::open(meta_path)
        .with_context(|| format!("failed to open existing meta {}", meta_path.display()))?;
    let reader = BufReader::new(file);
    let mut completed = HashMap::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(mut rec) = serde_json::from_str::<OutputMetaRow>(trimmed) else {
            continue;
        };
        if rec.status != "ok" {
            completed.remove(&rec.row_index);
            continue;
        }
        let Some(expected_sha) = rec.feature_sha256.as_deref() else {
            completed.remove(&rec.row_index);
            continue;
        };
        if let Some(inp) = rows.get(rec.row_index)
            && inp.audio_path == rec.audio_path
            && inp.clip_start_sec == rec.clip_start_sec
            && inp.clip_duration_sec == rec.clip_duration_sec
        {
            match read_row_bytes(&mut features_file, rec.row_index) {
                Ok(buf) if sha256_hex(&buf) == expected_sha => {
                    rec.track_id = inp.track_id.clone();
                    completed.insert(rec.row_index, rec);
                }
                _ => {
                    completed.remove(&rec.row_index);
                }
            }
        }
    }
    Ok(completed)
}

fn sanitize_finite(v: f64) -> Option<f64> {
    if v.is_finite() { Some(v) } else { None }
}

fn extract_one(fsio: &FsIo, row: &InputRow) -> ([f32; FEATURE_DIM], OutputMetaRow) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        extract_semantic_tone_v4_features_single_pass(
            fsio,
            Path::new(&row.audio_path),
            DEFAULT_WINDOW_SIZE,
            DEFAULT_OVERLAP_SIZE,
            row.clip_start_sec,
            row.clip_duration_sec,
            None,
        )
    }));

    match outcome {
        Ok(Ok(Some(extracted))) => {
            let row_bytes = encode_row_f32_le(&extracted.features_285);
            let digest = sha256_hex(&row_bytes);
            (
                extracted.features_285,
                OutputMetaRow {
                    row_index: row.row_index,
                    track_id: row.track_id.clone(),
                    audio_path: row.audio_path.clone(),
                    status: "ok".to_owned(),
                    error: None,
                    bpm: sanitize_finite(extracted.bpm),
                    bpm_confidence: sanitize_finite(extracted.bpm_confidence),
                    feel_hz: sanitize_finite(extracted.feel_hz),
                    key_id: Some(extracted.key_id),
                    duration: sanitize_finite(extracted.duration_sec),
                    clip_start_sec: row.clip_start_sec,
                    clip_duration_sec: row.clip_duration_sec,
                    feature_sha256: Some(digest),
                },
            )
        }
        Ok(Ok(None)) => (
            [0.0f32; FEATURE_DIM],
            OutputMetaRow {
                row_index: row.row_index,
                track_id: row.track_id.clone(),
                audio_path: row.audio_path.clone(),
                status: "error".to_owned(),
                error: Some("empty or cancelled audio decode".to_owned()),
                bpm: None,
                bpm_confidence: None,
                feel_hz: None,
                key_id: None,
                duration: None,
                clip_start_sec: row.clip_start_sec,
                clip_duration_sec: row.clip_duration_sec,
                feature_sha256: None,
            },
        ),
        Ok(Err(err)) => (
            [0.0f32; FEATURE_DIM],
            OutputMetaRow {
                row_index: row.row_index,
                track_id: row.track_id.clone(),
                audio_path: row.audio_path.clone(),
                status: "error".to_owned(),
                error: Some(format!("{err:#}")),
                bpm: None,
                bpm_confidence: None,
                feel_hz: None,
                key_id: None,
                duration: None,
                clip_start_sec: row.clip_start_sec,
                clip_duration_sec: row.clip_duration_sec,
                feature_sha256: None,
            },
        ),
        Err(_) => (
            [0.0f32; FEATURE_DIM],
            OutputMetaRow {
                row_index: row.row_index,
                track_id: row.track_id.clone(),
                audio_path: row.audio_path.clone(),
                status: "error".to_owned(),
                error: Some("panic during audio decode/feature extraction".to_owned()),
                bpm: None,
                bpm_confidence: None,
                feel_hz: None,
                key_id: None,
                duration: None,
                clip_start_sec: row.clip_start_sec,
                clip_duration_sec: row.clip_duration_sec,
                feature_sha256: None,
            },
        ),
    }
}

fn write_row_f32_le(file: &mut File, row_index: usize, vec: &[f32; FEATURE_DIM]) -> Result<()> {
    let buf = encode_row_f32_le(vec);
    let byte_offset = (row_index as u64) * (ROW_BYTES as u64);
    file.seek(SeekFrom::Start(byte_offset))?;
    file.write_all(&buf)?;
    Ok(())
}

fn lexically_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn normalize_path_for_alias_check(path: &Path) -> Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("failed to determine current working directory")?
            .join(path)
    };
    let lexical = lexically_normalize(&abs);
    if lexical.exists() {
        return fs::canonicalize(&lexical)
            .with_context(|| format!("failed to canonicalize {}", lexical.display()));
    }

    let mut tail = Vec::new();
    let mut cur = lexical.as_path();
    while !cur.exists() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        } else {
            break;
        }
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cur = parent,
            _ => break,
        }
    }
    let mut base = if cur.exists() {
        fs::canonicalize(cur)
            .with_context(|| format!("failed to canonicalize {}", cur.display()))?
    } else {
        cur.to_path_buf()
    };
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    Ok(base)
}

fn paths_alias(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn validate_distinct_paths(input: &Path, out_features: &Path, out_meta: &Path) -> Result<()> {
    let norm_in = normalize_path_for_alias_check(input)?;
    let norm_feat = normalize_path_for_alias_check(out_features)?;
    let norm_meta = normalize_path_for_alias_check(out_meta)?;

    ensure!(
        !paths_alias(&norm_in, &norm_feat),
        "--input and --out-features resolve to the same path: {}",
        norm_in.display()
    );
    ensure!(
        !paths_alias(&norm_in, &norm_meta),
        "--input and --out-meta resolve to the same path: {}",
        norm_in.display()
    );
    ensure!(
        !paths_alias(&norm_feat, &norm_meta),
        "--out-features and --out-meta resolve to the same path: {}",
        norm_feat.display()
    );
    Ok(())
}

fn create_unique_temp_file(target: &Path) -> Result<(PathBuf, File)> {
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("meta.jsonl");
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();

    for attempt in 0..1024u32 {
        let candidate = parent.join(format!(".{file_name}.tmp.{pid}.{nanos}.{attempt}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("failed to create unique temp file {}", candidate.display())
                });
            }
        }
    }
    bail!(
        "failed to allocate unique temp file for {} after 1024 attempts",
        target.display()
    );
}

fn ensure_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = parse_args()?;
    validate_distinct_paths(&args.input, &args.out_features, &args.out_meta)?;
    let started = Instant::now();

    let rows = load_input_jsonl(&args.input, args.clip_start_sec, args.clip_duration_sec)?;
    let total = rows.len();

    ensure_parent_dir(&args.out_features)?;
    ensure_parent_dir(&args.out_meta)?;

    let mut completed_meta: HashMap<usize, OutputMetaRow> = if args.resume {
        load_resumable_meta(&args.out_meta, &args.out_features, &rows)?
    } else {
        HashMap::new()
    };
    let skipped_resumed = completed_meta.len();

    let total_feature_bytes = (total as u64) * (ROW_BYTES as u64);
    let mut features_file = if args.resume && skipped_resumed > 0 && args.out_features.exists() {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&args.out_features)
            .with_context(|| format!("failed to open {}", args.out_features.display()))?;
        f.set_len(total_feature_bytes)?;
        f
    } else {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&args.out_features)
            .with_context(|| format!("failed to create {}", args.out_features.display()))?;
        f.set_len(total_feature_bytes)?;
        f
    };

    // Open meta checkpoint stream in append mode when resuming, or truncate when starting fresh.
    let meta_checkpoint_file = if args.resume && skipped_resumed > 0 && args.out_meta.exists() {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&args.out_meta)
            .with_context(|| format!("failed to open {} for append", args.out_meta.display()))?
    } else {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&args.out_meta)
            .with_context(|| format!("failed to create {}", args.out_meta.display()))?
    };
    let mut meta_checkpoint_writer = BufWriter::new(meta_checkpoint_file);

    let pending: Vec<&InputRow> = rows
        .iter()
        .filter(|r| !completed_meta.contains_key(&r.row_index))
        .collect();

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(args.threads)
        .build()
        .context("failed to build rayon thread pool")?;

    let fsio = Arc::new(FsIo::new());
    let mut newly_ok: usize = 0;
    let mut newly_failed: usize = 0;

    for chunk in pending.chunks(args.chunk_size) {
        let results: Vec<([f32; FEATURE_DIM], OutputMetaRow)> = pool.install(|| {
            chunk
                .par_iter()
                .map(|row| extract_one(&fsio, row))
                .collect()
        });

        for (vec, meta) in results {
            write_row_f32_le(&mut features_file, meta.row_index, &vec)?;
            serde_json::to_writer(&mut meta_checkpoint_writer, &meta)?;
            meta_checkpoint_writer.write_all(b"\n")?;
            if meta.status == "ok" {
                newly_ok += 1;
            } else {
                newly_failed += 1;
            }
            completed_meta.insert(meta.row_index, meta);
        }

        features_file.flush()?;
        meta_checkpoint_writer.flush()?;

        let done = skipped_resumed + newly_ok + newly_failed;
        let elapsed = started.elapsed().as_secs_f64().max(1e-6);
        let processed = newly_ok + newly_failed;
        let rate = processed as f64 / elapsed;
        let remaining = total.saturating_sub(done);
        let eta = if rate > 0.0 {
            remaining as f64 / rate
        } else {
            0.0
        };
        eprintln!(
            "[{done}/{total}] ok={} err={newly_failed} resumed={skipped_resumed} rate={rate:.2} tracks/s eta={eta:.1}s",
            skipped_resumed + newly_ok
        );
    }

    drop(meta_checkpoint_writer);
    features_file.sync_all()?;

    // Atomically rewrite canonical row-ordered metadata JSONL (exact 0..N order) using a unique
    // exclusive temp file so it can never collide with --input, --out-features, or --out-meta.
    let (tmp_meta_path, tmp_file) = create_unique_temp_file(&args.out_meta)?;
    let write_res: Result<()> = (|| {
        let mut writer = BufWriter::new(tmp_file);
        for row_idx in 0..total {
            let meta = completed_meta
                .get(&row_idx)
                .with_context(|| format!("missing metadata for row {row_idx}"))?;
            serde_json::to_writer(&mut writer, meta)?;
            writer.write_all(b"\n")?;
        }
        writer.flush()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_meta_path);
        return Err(err);
    }
    if args.out_meta.exists() {
        fs::remove_file(&args.out_meta)?;
    }
    fs::rename(&tmp_meta_path, &args.out_meta)?;

    let elapsed_sec = started.elapsed().as_secs_f64();
    let processed = newly_ok + newly_failed;
    let summary = RunSummary {
        total,
        ok: skipped_resumed + newly_ok,
        skipped_resumed,
        failed: newly_failed,
        elapsed_sec,
        tracks_per_sec: if elapsed_sec > 0.0 {
            processed as f64 / elapsed_sec
        } else {
            0.0
        },
        out_features: args.out_features.display().to_string(),
        out_meta: args.out_meta.display().to_string(),
    };
    println!("{}", serde_json::to_string(&summary)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rune_v4_batch_test_{tag}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn validate_distinct_paths_rejects_aliases_and_accepts_distinct() {
        let dir = temp_test_dir("alias");
        let input = dir.join("manifest.jsonl");
        fs::write(&input, "").expect("write input");
        let out_feat = dir.join("features_285.f32");
        let out_meta = dir.join("features_meta.jsonl");

        assert!(validate_distinct_paths(&input, &out_feat, &out_meta).is_ok());

        // Direct equality
        assert!(validate_distinct_paths(&input, &input, &out_meta).is_err());
        assert!(validate_distinct_paths(&input, &out_feat, &input).is_err());
        assert!(validate_distinct_paths(&input, &out_feat, &out_feat).is_err());

        // Lexical `..` alias on non-existent output path
        let alias_feat = dir.join("sub").join("..").join("features_285.f32");
        assert!(validate_distinct_paths(&input, &out_feat, &alias_feat).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_unique_temp_file_is_exclusive_and_distinct() {
        let dir = temp_test_dir("uniq_tmp");
        let target = dir.join("features_meta.jsonl");
        let (p1, f1) = create_unique_temp_file(&target).expect("first temp file");
        let (p2, f2) = create_unique_temp_file(&target).expect("second temp file");
        drop(f1);
        drop(f2);
        assert_ne!(p1, p2);
        assert_ne!(p1, target);
        assert_ne!(p2, target);
        assert!(p1.exists() && p2.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_resumable_meta_verifies_feature_row_sha256() {
        let dir = temp_test_dir("resume_sha");
        let feat_path = dir.join("features_285.f32");
        let meta_path = dir.join("features_meta.jsonl");

        let rows = vec![
            InputRow {
                row_index: 0,
                track_id: "t0".to_owned(),
                audio_path: "a.flac".to_owned(),
                clip_start_sec: None,
                clip_duration_sec: None,
            },
            InputRow {
                row_index: 1,
                track_id: "t1".to_owned(),
                audio_path: "b.flac".to_owned(),
                clip_start_sec: None,
                clip_duration_sec: None,
            },
            InputRow {
                row_index: 2,
                track_id: "t2".to_owned(),
                audio_path: "c.flac".to_owned(),
                clip_start_sec: None,
                clip_duration_sec: None,
            },
        ];

        let vec0 = [0.25f32; FEATURE_DIM];
        let vec1 = [0.50f32; FEATURE_DIM];
        let vec1_corrupt = [0.0f32; FEATURE_DIM];
        let vec2 = [0.75f32; FEATURE_DIM];

        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&feat_path)
            .expect("create features file");
        write_row_f32_le(&mut f, 0, &vec0).expect("write row 0");
        // Row 1 on disk has corrupted/zeroed bytes different from its checkpoint digest
        write_row_f32_le(&mut f, 1, &vec1_corrupt).expect("write row 1");
        write_row_f32_le(&mut f, 2, &vec2).expect("write row 2");
        f.flush().expect("flush");
        drop(f);

        let sha0 = sha256_hex(&encode_row_f32_le(&vec0));
        let sha1 = sha256_hex(&encode_row_f32_le(&vec1));

        let recs = [
            // Row 0: valid digest matching disk bytes -> MUST resume
            OutputMetaRow {
                row_index: 0,
                track_id: "t0".to_owned(),
                audio_path: "a.flac".to_owned(),
                status: "ok".to_owned(),
                error: None,
                bpm: Some(120.0),
                bpm_confidence: Some(0.9),
                feel_hz: Some(2.0),
                key_id: Some(0),
                duration: Some(10.0),
                clip_start_sec: None,
                clip_duration_sec: None,
                feature_sha256: Some(sha0),
            },
            // Row 1: digest mismatch against disk bytes -> MUST NOT resume
            OutputMetaRow {
                row_index: 1,
                track_id: "t1".to_owned(),
                audio_path: "b.flac".to_owned(),
                status: "ok".to_owned(),
                error: None,
                bpm: Some(120.0),
                bpm_confidence: Some(0.9),
                feel_hz: Some(2.0),
                key_id: Some(0),
                duration: Some(10.0),
                clip_start_sec: None,
                clip_duration_sec: None,
                feature_sha256: Some(sha1),
            },
            // Row 2: legacy checkpoint missing feature_sha256 -> MUST NOT resume
            OutputMetaRow {
                row_index: 2,
                track_id: "t2".to_owned(),
                audio_path: "c.flac".to_owned(),
                status: "ok".to_owned(),
                error: None,
                bpm: Some(120.0),
                bpm_confidence: Some(0.9),
                feel_hz: Some(2.0),
                key_id: Some(0),
                duration: Some(10.0),
                clip_start_sec: None,
                clip_duration_sec: None,
                feature_sha256: None,
            },
        ];
        let mut meta_lines = String::new();
        for rec in &recs {
            meta_lines.push_str(&serde_json::to_string(rec).expect("serialize"));
            meta_lines.push('\n');
        }
        fs::write(&meta_path, meta_lines).expect("write meta");

        let resumed = load_resumable_meta(&meta_path, &feat_path, &rows).expect("load resumable");
        assert!(
            resumed.contains_key(&0),
            "row 0 with matching SHA-256 should resume"
        );
        assert!(
            !resumed.contains_key(&1),
            "row 1 with mismatched feature bytes must be re-extracted"
        );
        assert!(
            !resumed.contains_key(&2),
            "row 2 without feature_sha256 must be re-extracted"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_resumable_meta_refreshes_track_id_when_manifest_changes() {
        let dir = temp_test_dir("resume_track_id");
        let feat_path = dir.join("features_285.f32");
        let meta_path = dir.join("features_meta.jsonl");

        let rows = vec![InputRow {
            row_index: 0,
            track_id: "track_B".to_owned(),
            audio_path: "same_audio.flac".to_owned(),
            clip_start_sec: Some(5.0),
            clip_duration_sec: Some(30.0),
        }];

        let vec0 = [0.42f32; FEATURE_DIM];
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&feat_path)
            .expect("create features file");
        write_row_f32_le(&mut f, 0, &vec0).expect("write row 0");
        f.flush().expect("flush");
        drop(f);

        let sha0 = sha256_hex(&encode_row_f32_le(&vec0));
        let stale_rec = OutputMetaRow {
            row_index: 0,
            track_id: "track_A".to_owned(),
            audio_path: "same_audio.flac".to_owned(),
            status: "ok".to_owned(),
            error: None,
            bpm: Some(128.0),
            bpm_confidence: Some(0.95),
            feel_hz: Some(2.13),
            key_id: Some(3),
            duration: Some(30.0),
            clip_start_sec: Some(5.0),
            clip_duration_sec: Some(30.0),
            feature_sha256: Some(sha0.clone()),
        };
        let meta_line = format!(
            "{}\n",
            serde_json::to_string(&stale_rec).expect("serialize")
        );
        fs::write(&meta_path, meta_line).expect("write meta");

        let resumed = load_resumable_meta(&meta_path, &feat_path, &rows).expect("load resumable");
        let row = resumed
            .get(&0)
            .expect("matching audio path/clip/feature bytes should resume");
        assert_eq!(
            row.track_id, "track_B",
            "resumed metadata must refresh track_id from the current manifest row"
        );
        assert_eq!(row.feature_sha256.as_deref(), Some(sha0.as_str()));
        assert_eq!(row.bpm, Some(128.0));

        let _ = fs::remove_dir_all(&dir);
    }
}
