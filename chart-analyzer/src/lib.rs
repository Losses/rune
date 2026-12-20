//! A port of a Python prototype of the music analyzer that analyses a song into a
//! `Chart`. Parity with the Python is the goal, so that the
//! modules follow its functions one for one: `front` is `front()`, `back` is `back()` with the
//! tempo and beat pieces in `tempo`, the sections and phrases in `sections` and the event
//! streams and lead in `streams`, `decode` is `load()`.

/// How many FFT plan sizes each plan cache keeps; a size asked for after that is planned for the
/// call alone, so the caches cannot grow with whatever sizes a caller asks for.
pub(crate) const MAX_FFT_PLANS: usize = 64;

pub mod back;
pub mod bundle;
pub mod chart;
pub mod compat_v1;
#[cfg(feature = "count-construction")]
pub mod construction;
pub mod curves;
pub mod decode;
pub mod diag;
pub mod drum;
pub mod front;
#[cfg(test)]
mod front_whole;
pub mod kick_roll;
pub mod loudness;
pub(crate) mod meter;
pub use meter::{MAX_LAG_BEATS, MIN_LAG_BEATS};
pub mod ndimage;
pub mod np;
pub mod onset_diag;
pub mod operators;
pub mod params;
pub mod prior;
#[cfg(test)]
mod probe;
pub mod sections;
#[cfg(feature = "simd")]
pub mod simd;
pub mod streams;
pub mod tempo;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::Result;
use fsio::FsIo;
/// What [`analyze_source`] reads: symphonia's, as the player's own sources are.
pub use symphonia::core::io::MediaSource;

pub use bundle::{AnalysisBundle, AnticipationSpan, anticipation_spans};
pub use chart::Chart;
pub use params::Params;
pub use prior::{PriorValue, SanitizedPrior, SemanticPrior};

/// The chart of mono samples at 22050 Hz.
pub fn analyze(samples: &[f32]) -> Chart {
    let params = Params::default();
    back::back_with(&front::front_with(samples, &params), None, &params)
}

/// The [`AnalysisBundle`] of mono samples at 22050 Hz: [`analyze`]'s chart (`to_chart`) and the
/// features the chart does not carry.
pub fn analyze_bundle(samples: &[f32]) -> AnalysisBundle {
    let params = Params::default();
    back::back_bundle_with(&front::front_with(samples, &params), None, &params)
}

/// [`analyze_bundle`] with `params` in place of the defaults. Fails when [`Params::validate`]
/// does.
pub fn analyze_bundle_with(samples: &[f32], params: &Params) -> Result<AnalysisBundle> {
    params.validate()?;
    Ok(back::back_bundle_with(
        &front::front_with(samples, params),
        None,
        params,
    ))
}

/// [`analyze_with`] with a semantic prior: soft hints about the song that the analysis fuses with
/// its own evidence (see [`prior`]). `None`, an empty prior and one whose every hint is rejected
/// give [`analyze_with`]'s chart to the bit.
pub fn analyze_with_prior(
    samples: &[f32],
    prior: Option<&SemanticPrior>,
    params: &Params,
) -> Result<Chart> {
    params.validate()?;
    Ok(back::back_with_prior(
        &front::front_with(samples, params),
        None,
        prior,
        params,
    ))
}

/// [`analyze_bundle_with`] with a semantic prior (see [`analyze_with_prior`]).
pub fn analyze_bundle_with_prior(
    samples: &[f32],
    prior: Option<&SemanticPrior>,
    params: &Params,
) -> Result<AnalysisBundle> {
    params.validate()?;
    Ok(back::back_bundle_with_prior(
        &front::front_with(samples, params),
        None,
        prior,
        params,
    ))
}

/// [`analyze`] and the [`diag::Diagnostics`] of the analysis; the chart is the same one.
pub fn analyze_diag(samples: &[f32]) -> (Chart, diag::Diagnostics) {
    let params = Params::default();
    back::back_with_diag(&front::front_with(samples, &params), None, &params)
}

/// [`analyze`] with `params` in place of the defaults. Fails when [`Params::validate`] does.
pub fn analyze_with(samples: &[f32], params: &Params) -> Result<Chart> {
    params.validate()?;
    Ok(back::back_with(
        &front::front_with(samples, params),
        None,
        params,
    ))
}

/// The chart of the audio file at `path`: its title is the file's stem, its `audio` the path
/// as given, its `analysis_seconds` the time decoding and analysing took. Setting `cancel` (from
/// another thread) stops it at the next decoded packet with [`decode::Cancelled`], so that an
/// analysis nobody waits for any more does not run to its end.
pub fn analyze_file(fsio: &FsIo, path: &Path, cancel: &AtomicBool) -> Result<Chart> {
    analyze_file_with(fsio, path, cancel, &Params::default())
}

/// The bundle of the audio file at `path`, titled and timed as [`analyze_file`]'s chart is.
pub fn analyze_file_bundle(
    fsio: &FsIo,
    path: &Path,
    cancel: &AtomicBool,
) -> Result<AnalysisBundle> {
    analyze_file_bundle_with(fsio, path, cancel, &Params::default())
}

/// [`analyze_file_bundle`] with `params` in place of the defaults. Fails when
/// [`Params::validate`] does, before anything is read.
pub fn analyze_file_bundle_with(
    fsio: &FsIo,
    path: &Path,
    cancel: &AtomicBool,
    params: &Params,
) -> Result<AnalysisBundle> {
    analyze_file_bundle_with_prior(fsio, path, cancel, None, params)
}

/// [`analyze_file_bundle_with`] with a semantic prior (see [`analyze_with_prior`]).
pub fn analyze_file_bundle_with_prior(
    fsio: &FsIo,
    path: &Path,
    cancel: &AtomicBool,
    prior: Option<&SemanticPrior>,
    params: &Params,
) -> Result<AnalysisBundle> {
    params.validate()?;
    let start = Instant::now();
    let mut front = front::FrontBuilder::with_params(front::BLOCK, params);
    decode::decode_with(fsio, path, cancel, &mut |samples| front.push(samples))?;
    if cancel.load(Ordering::Relaxed) {
        return Err(decode::Cancelled.into());
    }
    let mut bundle = back::back_bundle_with_prior(&front.finish(), None, prior, params);
    bundle.analysis_seconds = np::round_to(start.elapsed().as_secs_f64(), 2);
    bundle.title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    bundle.audio = path.display().to_string();
    Ok(bundle)
}

/// [`analyze_file`] with `params` in place of the defaults. Fails when [`Params::validate`] does,
/// before anything is read.
pub fn analyze_file_with(
    fsio: &FsIo,
    path: &Path,
    cancel: &AtomicBool,
    params: &Params,
) -> Result<Chart> {
    analyze_file_with_prior(fsio, path, cancel, None, params)
}

/// [`analyze_file_with`] with a semantic prior (see [`analyze_with_prior`]).
pub fn analyze_file_with_prior(
    fsio: &FsIo,
    path: &Path,
    cancel: &AtomicBool,
    prior: Option<&SemanticPrior>,
    params: &Params,
) -> Result<Chart> {
    params.validate()?;
    let start = Instant::now();
    let mut front = front::FrontBuilder::with_params(front::BLOCK, params);
    decode::decode_with(fsio, path, cancel, &mut |samples| front.push(samples))?;
    let mut chart = finish(front, cancel, start, prior, params)?;
    chart.title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // As given: on Android it can be a content URI, which is no real path.
    chart.audio = path.display().to_string();
    Ok(chart)
}

/// [`analyze_file_with`] and the [`diag::Diagnostics`] of the analysis. The chart is the one
/// [`analyze_file_with`] gives, to the byte (but for `analysis_seconds`).
pub fn analyze_file_diag(
    fsio: &FsIo,
    path: &Path,
    cancel: &AtomicBool,
    params: &Params,
) -> Result<(Chart, diag::Diagnostics)> {
    params.validate()?;
    let start = Instant::now();
    let mut front = front::FrontBuilder::with_params(front::BLOCK, params);
    decode::decode_with(fsio, path, cancel, &mut |samples| front.push(samples))?;
    if cancel.load(Ordering::Relaxed) {
        return Err(decode::Cancelled.into());
    }
    let (mut chart, diag) = back::back_with_diag(&front.finish(), None, params);
    chart.analysis_seconds = np::round_to(start.elapsed().as_secs_f64(), 2);
    chart.title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    chart.audio = path.display().to_string();
    Ok((chart, diag))
}

/// The chart of audio that is no file at a path, such as the whole of a streamed track (see
/// [`decode::decode_source_with`]); `name` is its title and its `audio`. Cancelled as
/// [`analyze_file`] is.
pub fn analyze_source(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    name: &str,
    cancel: &AtomicBool,
) -> Result<Chart> {
    analyze_source_with(source, extension, name, cancel, &Params::default())
}

/// [`analyze_source`] with `params` in place of the defaults. Fails when [`Params::validate`]
/// does, before anything is read.
pub fn analyze_source_with(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    name: &str,
    cancel: &AtomicBool,
    params: &Params,
) -> Result<Chart> {
    params.validate()?;
    let start = Instant::now();
    let mut front = front::FrontBuilder::with_params(front::BLOCK, params);
    decode::decode_source_with(source, extension, cancel, &mut |samples| {
        front.push(samples)
    })?;
    let mut chart = finish(front, cancel, start, None, params)?;
    chart.title = name.to_owned();
    chart.audio = name.to_owned();
    Ok(chart)
}

/// The analysis bundle of audio that is no file at a path (see [`analyze_source`]): what
/// [`analyze_source`] reads, with what the bundle holds besides the chart. `to_chart` of it is
/// the chart of [`analyze_source`] but for its `analysis_seconds`.
pub fn analyze_source_bundle(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    name: &str,
    cancel: &AtomicBool,
) -> Result<AnalysisBundle> {
    analyze_source_bundle_with(source, extension, name, cancel, &Params::default())
}

/// [`analyze_source_bundle`] with `params` in place of the defaults. Fails when
/// [`Params::validate`] does, before anything is read.
pub fn analyze_source_bundle_with(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    name: &str,
    cancel: &AtomicBool,
    params: &Params,
) -> Result<AnalysisBundle> {
    params.validate()?;
    let start = Instant::now();
    let mut front = front::FrontBuilder::with_params(front::BLOCK, params);
    decode::decode_source_with(source, extension, cancel, &mut |samples| {
        front.push(samples)
    })?;
    // The back end takes a good part of a second and cannot be stopped half way.
    if cancel.load(Ordering::Relaxed) {
        return Err(decode::Cancelled.into());
    }
    let mut bundle = back::back_bundle_with_prior(&front.finish(), None, None, params);
    if cancel.load(Ordering::Relaxed) {
        return Err(decode::Cancelled.into());
    }
    bundle.analysis_seconds = np::round_to(start.elapsed().as_secs_f64(), 2);
    bundle.title = name.to_owned();
    bundle.audio = name.to_owned();
    Ok(bundle)
}

/// The back end of an analysis whose samples `front` took, unless it was cancelled meanwhile.
fn finish(
    front: front::FrontBuilder,
    cancel: &AtomicBool,
    start: Instant,
    prior: Option<&SemanticPrior>,
    params: &Params,
) -> Result<Chart> {
    // The back end takes a good part of a second and cannot be stopped half way.
    if cancel.load(Ordering::Relaxed) {
        return Err(decode::Cancelled.into());
    }
    let mut chart = back::back_with_prior(&front.finish(), None, prior, params);
    if cancel.load(Ordering::Relaxed) {
        return Err(decode::Cancelled.into());
    }
    chart.analysis_seconds = np::round_to(start.elapsed().as_secs_f64(), 2);
    Ok(chart)
}

/// [`analyze`] with the meter tree of the whole song (`Chart::meter_tree`).
pub fn analyze_with_meter_tree(samples: &[f32]) -> Chart {
    let params = Params::default();
    back::back_with_meter_tree(&front::front_with(samples, &params), None, &params)
}

/// The meter tree of upstream PR #1071, a diagnostic analysis for `examples/meter_tree`. No
/// default path runs it: the analyzer's beats stay the clock.
pub mod meter_tree;

/// Which lane-parallel kernels run (`simd:v1(median17)`, or `scalar`), for the key of a cache of
/// results : a result made with other kernels is never reused.
pub fn simd_config() -> String {
    #[cfg(feature = "simd")]
    {
        simd::config()
    }
    #[cfg(not(feature = "simd"))]
    {
        "scalar".to_string()
    }
}

#[cfg(test)]
mod meter_tree_guard {
    use super::*;

    /// 10 s of clicks at 120 bpm, longer than one tempo window.
    fn clicks() -> Vec<f32> {
        let mut x = vec![0.0f32; 10 * 22050];
        for beat in 0..20 {
            for k in 0..200 {
                if let Some(v) = x.get_mut(beat * 11025 + k) {
                    *v = 0.8 * (1.0 - k as f32 / 200.0);
                }
            }
        }
        x
    }

    /// The playback chart never runs the meter tree (`Chart::meter_tree` stays `None`): its values
    /// are not tuned for the default path, so the day someone wires it into `analyze` this test
    /// turns red. Only `analyze_with_meter_tree` computes it.
    #[test]
    fn the_default_analysis_runs_no_meter_tree() {
        let audio = clicks();
        assert!(analyze(&audio).meter_tree.is_none());
        assert!(analyze_with_meter_tree(&audio).meter_tree.is_some());
    }
}
