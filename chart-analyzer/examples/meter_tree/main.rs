//! Analyze meter and tempo from Rune's streaming audio front end.
//! Build with `cargo build --release -p chart_analyzer --example meter_tree`.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf, absolute};
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use std::{env, process, thread};

use anyhow::{Context, Result, anyhow, bail, ensure};
use chart_analyzer::{
    decode::decode_source_with,
    front::{MeterBuilder, SR},
    meter_tree::{self, MeterState},
    np::round_to,
};
use serde::ser::{Serialize, SerializeSeq, Serializer};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

const USAGE: &str = "Usage: meter_tree [OPTIONS] FILE_OR_DIRECTORY...
  -o, --output FILE            Write JSON to FILE (default: stdout)
  -w, --workers N              Analyze up to N tracks at once (default: 1)
      --switch-penalty X       Penalty per meter/state switch (default: 3.6)
      --shifting-baseline X    Minimum similarity for fixed meter (default: 0.13)
      --include-tempo-curve    Include tempo and clarity samples
      --compact                Write single-line JSON
  -h, --help                   Print this help";

struct Options {
    output: Option<PathBuf>,
    workers: usize,
    penalty: f64,
    baseline: f64,
    curve: bool,
    compact: bool,
}

fn arguments() -> Result<(Options, Vec<PathBuf>)> {
    let mut options = Options {
        output: None,
        workers: 1,
        penalty: meter_tree::DEFAULT_SWITCH_PENALTY,
        baseline: meter_tree::DEFAULT_SHIFTING_BASELINE,
        curve: false,
        compact: false,
    };
    let mut inputs = Vec::new();
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || {
            args.next()
                .with_context(|| format!("missing value for {arg:?}"))?
                .into_string()
                .map_err(|_| anyhow!("expected a number for {arg:?}"))
        };
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                process::exit(0);
            }
            Some("-o" | "--output") => {
                options.output = Some(args.next().context("missing output path")?.into())
            }
            Some("-w" | "--workers") => options.workers = number()?.parse()?,
            Some("--switch-penalty") => options.penalty = number()?.parse()?,
            Some("--shifting-baseline") => options.baseline = number()?.parse()?,
            Some("--include-tempo-curve") => options.curve = true,
            Some("--compact") => options.compact = true,
            Some("--") => {
                inputs.extend(args.map(PathBuf::from));
                break;
            }
            Some(s) if s.starts_with('-') => bail!("unknown option {s}\n{USAGE}"),
            _ => inputs.push(PathBuf::from(arg)),
        }
    }
    ensure!(!inputs.is_empty(), "{USAGE}");
    ensure!(options.workers > 0, "worker count must be positive");
    ensure!(
        options.penalty.is_finite() && options.baseline.is_finite(),
        "expected finite scores"
    );
    Ok((options, inputs))
}

fn collect_inputs(inputs: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    const AUDIO: &[&str] = &[
        "flac", "wav", "mp3", "m4a", "aac", "ogg", "opus", "aiff", "aif",
    ];
    let mut files = Vec::new();
    for input in inputs {
        if input.is_file() {
            files.push(input);
            continue;
        }
        let start = files.len();
        for entry in fs::read_dir(&input).with_context(|| format!("reading {}", input.display()))? {
            let path = entry?.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| AUDIO.iter().any(|ext| s.eq_ignore_ascii_case(ext)))
            {
                files.push(path);
            }
        }
        files[start..].sort_by_cached_key(|path| {
            let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
            let digits = name
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .unwrap_or_default();
            (digits.parse::<u64>().unwrap_or(999999), name)
        });
    }
    ensure!(!files.is_empty(), "No audio files found.");
    Ok(files)
}

fn analyze(path: &Path, options: &Options) -> Result<Value> {
    let start = Instant::now();
    let mut front = MeterBuilder::with_block(64);
    decode_source_with(
        Box::new(File::open(path)?),
        path.extension().and_then(|s| s.to_str()),
        &AtomicBool::new(false),
        &mut |chunk| front.push(chunk),
    )
    .with_context(|| format!("decoding {}", path.display()))?;
    let front = front.finish();
    ensure!(
        front.samples() > 0,
        "no audio samples in {}",
        path.display()
    );
    let duration = front.samples() as f64 / SR as f64;
    let (tempo, segments) =
        meter_tree::analyze(front, options.penalty, options.baseline, options.curve);
    let mut meters = BTreeSet::new();
    let (mut steady, mut shifting, mut free) = (0.0, 0.0, 0.0);
    for segment in &segments {
        let span = segment.t1 - segment.t0;
        match segment.state {
            MeterState::Meter => {
                steady += span;
                meters.insert(segment.meter.as_str());
            }
            MeterState::Shifting => shifting += span,
            MeterState::Free => free += span,
        }
    }
    let pct = |seconds: f64| round_to(seconds / duration * 100.0, 1);
    let elapsed = start.elapsed().as_secs_f64();
    let name = path.file_name().unwrap().to_string_lossy();
    eprintln!(
        "Done {name} ({duration:.0}s, {elapsed:.1}s) | bpm={} | pulsed={}% | meters={meters:?}",
        tempo.median_bpm,
        pct(steady + shifting)
    );
    let result = json!({
        "file": name,
        "path": absolute(path)?.to_string_lossy(),
        "duration": round_to(duration, 2),
        "elapsed_sec": round_to(elapsed, 2),
        "tempo": tempo,
        "segments": segments,
        "summary": {
            "steady_meter_pct": pct(steady),
            "shifting_pct": pct(shifting),
            "free_pct": pct(free),
            "pulsed_pct": pct(steady + shifting),
            "meters_found": meters,
        }
    });
    Ok(result)
}

fn run(
    serializer: impl Serializer<Ok = (), Error = serde_json::Error>,
    files: &[PathBuf],
    single: bool,
    options: &Options,
) -> Result<()> {
    if single {
        return Ok(analyze(&files[0], options)?.serialize(serializer)?);
    }
    let mut results = serializer.serialize_seq(Some(files.len()))?;
    // Bound pending results to one batch even if the first track takes longest.
    for batch in files.chunks(options.workers) {
        if batch.len() == 1 {
            results.serialize_element(&analyze(&batch[0], options)?)?;
        } else {
            thread::scope(|scope| -> Result<()> {
                let jobs = batch
                    .iter()
                    .map(|path| {
                        thread::Builder::new().spawn_scoped(scope, || analyze(path, options))
                    })
                    .collect::<io::Result<Vec<_>>>()?;
                for job in jobs {
                    let result = job
                        .join()
                        .map_err(|_| anyhow!("analysis worker panicked"))??;
                    results.serialize_element(&result)?;
                }
                Ok(())
            })?;
        }
    }
    Ok(results.end()?)
}

fn main() -> Result<()> {
    let (options, inputs) = arguments()?;
    let single = inputs.len() == 1 && inputs[0].is_file();
    let files = collect_inputs(inputs)?;
    let write = |out: &mut dyn Write| -> Result<()> {
        let mut writer = BufWriter::new(out);
        if options.compact {
            run(
                &mut serde_json::Serializer::new(&mut writer),
                &files,
                single,
                &options,
            )?;
        } else {
            run(
                &mut serde_json::Serializer::pretty(&mut writer),
                &files,
                single,
                &options,
            )?;
        }
        writeln!(writer)?;
        Ok(writer.flush()?)
    };
    if let Some(target) = &options.output {
        let permissions = if target.try_exists()? {
            let output = target.canonicalize()?;
            for path in &files {
                ensure!(
                    path.canonicalize()? != output,
                    "output would overwrite input: {}",
                    path.display()
                );
            }
            Some(fs::metadata(target)?.permissions())
        } else {
            None
        };
        // Replace only after every track has been analyzed and the JSON flushed.
        let mut pending =
            NamedTempFile::new_in(target.parent().context("missing output directory")?)?;
        write(&mut pending)?;
        if let Some(permissions) = permissions {
            pending.as_file().set_permissions(permissions)?;
        }
        pending.persist(target)?;
        Ok(())
    } else {
        write(&mut io::stdout().lock())
    }
}
