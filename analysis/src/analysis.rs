use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use anyhow::Result;
use tokio_util::sync::CancellationToken;

use fsio::FsIo;

use crate::{
    analyzer::core_analyzer::Analyzer,
    measure_time,
    utils::{audio_description::AudioDescription, features::*},
};

struct FeatureFilterBanks {
    chroma_filter_bank: Vec<Vec<f32>>,
    bark_scale: Vec<f32>,
    mel_filter_bank: Vec<SparseFilter>,
}

fn cached_filter_banks(window_size: usize) -> Arc<FeatureFilterBanks> {
    static CACHE: OnceLock<RwLock<HashMap<usize, Arc<FeatureFilterBanks>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(banks) = cache
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&window_size)
    {
        return Arc::clone(banks);
    }
    let sr = crate::ANALYSIS_SAMPLE_RATE as f32;
    let banks = Arc::new(FeatureFilterBanks {
        chroma_filter_bank: create_chroma_filter_bank(
            12, // Number of chroma bins
            sr,
            window_size,
            5.0,   // Center octave
            2.0,   // Octave width
            true,  // Base C
            440.0, // A440
        ),
        bark_scale: create_bark_scale(window_size / 2, sr, window_size),
        mel_filter_bank: create_sparse_mel_filter_bank(13, sr, window_size),
    });
    let mut guard = cache
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(guard.entry(window_size).or_insert(banks))
}

#[derive(Debug, Clone, Copy)]
pub struct AudioStat {
    pub sample_rate: u32,
    pub duration: f64,
    pub total_samples: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct AnalysisParameter {
    pub window_size: usize,
    pub overlap_size: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct AnalysisResult {
    pub stat: AudioStat,
    pub parameters: AnalysisParameter,
    pub rms: f32,
    pub zcr: usize,
    pub energy: f32,
    pub spectral_centroid: f32,
    pub spectral_flatness: f32,
    pub spectral_flux: f32,
    pub spectral_slope: f32,
    pub spectral_rolloff: f32,
    pub spectral_spread: f32,
    pub spectral_skewness: f32,
    pub spectral_kurtosis: f32,
    pub chromagram: [f32; 12],
    pub perceptual_spread: f32,
    pub perceptual_sharpness: f32,
    pub perceptual_loudness: [f32; 24],
    pub mfcc: [f32; 13],
}

impl AnalysisResult {
    /// Invalid floating point input/results must never be persisted as current analysis.
    pub fn is_finite(&self) -> bool {
        [
            self.rms,
            self.energy,
            self.spectral_centroid,
            self.spectral_flatness,
            self.spectral_flux,
            self.spectral_slope,
            self.spectral_rolloff,
            self.spectral_spread,
            self.spectral_skewness,
            self.spectral_kurtosis,
            self.perceptual_spread,
            self.perceptual_sharpness,
        ]
        .iter()
        .chain(self.chromagram.iter())
        .chain(self.perceptual_loudness.iter())
        .chain(self.mfcc.iter())
        .all(|x| x.is_finite())
    }
}

fn build_analysis_result(
    audio_desc: AudioDescription,
    window_size: usize,
    overlap_size: usize,
) -> Result<AnalysisResult> {
    let half = window_size / 2;
    anyhow::ensure!(
        audio_desc.spectrum.len() >= half,
        "spectrum length {} shorter than window half {}",
        audio_desc.spectrum.len(),
        half
    );
    let amp_spectrum = &audio_desc.spectrum[..half];

    // Calculate spectral features
    let spectral_centroid = spectral_centroid(amp_spectrum);
    let spectral_flatness = spectral_flatness(amp_spectrum);
    let spectral_flux = spectral_flux_from_zero(amp_spectrum, window_size);
    let spectral_slope = spectral_slope(
        amp_spectrum,
        crate::ANALYSIS_SAMPLE_RATE as f32,
        window_size,
    );
    let spectral_rolloff = spectral_rolloff(amp_spectrum, crate::ANALYSIS_SAMPLE_RATE as f32);
    let (spectral_spread, spectral_skewness, spectral_kurtosis) =
        spectral_shape_moments(amp_spectrum);

    let banks = cached_filter_banks(window_size);
    let mut chromagram = [0.0f32; 12];
    chroma_into(amp_spectrum, &banks.chroma_filter_bank, &mut chromagram);

    let loudness = loudness(amp_spectrum, &banks.bark_scale, None)?;
    let perceptual_spread = perceptual_spread_from_loudness(&loudness)?;
    let perceptual_sharpness = perceptual_sharpness_from_loudness(&loudness)?;
    let perceptual_loudness: [f32; 24] = loudness
        .specific
        .try_into()
        .map_err(|v: Vec<f32>| anyhow::anyhow!("Expected 24 Bark bands, got {}", v.len()))?;

    let mfcc: [f32; 13] = mfcc_sparse(amp_spectrum, &banks.mel_filter_bank, 13, window_size)?
        .try_into()
        .map_err(|v: Vec<f32>| anyhow::anyhow!("Expected 13 MFCC coefficients, got {}", v.len()))?;

    // Create and return the analysis result
    let result = AnalysisResult {
        stat: AudioStat {
            sample_rate: audio_desc.sample_rate,
            duration: audio_desc.duration,
            total_samples: audio_desc.total_samples,
        },
        parameters: AnalysisParameter {
            window_size,
            overlap_size,
        },
        rms: audio_desc.rms,
        zcr: audio_desc.zcr,
        energy: audio_desc.energy,
        spectral_centroid,
        spectral_flatness,
        spectral_flux,
        spectral_slope,
        spectral_rolloff,
        spectral_spread,
        spectral_skewness,
        spectral_kurtosis,
        chromagram,
        perceptual_loudness,
        perceptual_spread,
        perceptual_sharpness,
        mfcc,
    };
    anyhow::ensure!(result.is_finite(), "Analysis produced non-finite features");
    Ok(result)
}

/// Streaming single-pass acoustic analyzer that consumes already-decoded mono `f32` PCM
/// chunks at their native sample rate and produces the exact same 61-D `AnalysisResult`
/// as [`analyze_audio`].
pub struct StreamingAnalyzer {
    analyzer: Analyzer,
    window_size: usize,
    overlap_size: usize,
}

impl StreamingAnalyzer {
    pub fn new(
        window_size: usize,
        overlap_size: usize,
        cancel_token: Option<CancellationToken>,
    ) -> Result<Self> {
        anyhow::ensure!(
            window_size >= 2 && window_size.is_multiple_of(2) && overlap_size < window_size,
            "Invalid analysis window/overlap"
        );
        Ok(Self {
            analyzer: Analyzer::new(window_size, overlap_size, cancel_token),
            window_size,
            overlap_size,
        })
    }

    /// Push a chunk of mono `f32` samples decoded at `sample_rate` Hz.
    pub fn push_mono_samples(&mut self, sample_rate: u32, mono: &[f32]) {
        self.analyzer.push_mono_samples(sample_rate, mono);
    }

    /// Finish streaming and compute the final `AnalysisResult`.
    pub fn finish(self) -> Result<Option<AnalysisResult>> {
        let Some(audio_desc) = self.analyzer.finish_mono_stream() else {
            return Ok(None);
        };
        Ok(Some(build_analysis_result(
            audio_desc,
            self.window_size,
            self.overlap_size,
        )?))
    }
}

pub fn analyze_audio(
    fsio: &FsIo,
    file_path: &str,
    window_size: usize,
    overlap_size: usize,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<AnalysisResult>> {
    anyhow::ensure!(
        window_size >= 2 && window_size.is_multiple_of(2) && overlap_size < window_size,
        "Invalid analysis window/overlap"
    );
    let mut analyzer = Analyzer::new(window_size, overlap_size, cancel_token);

    let audio_desc = measure_time!("Analyzer", analyzer.process(fsio, file_path))?;

    let Some(audio_desc) = audio_desc else {
        return Ok(None);
    };

    Ok(Some(build_analysis_result(
        audio_desc,
        window_size,
        overlap_size,
    )?))
}

/// Analyze an in-memory audio buffer without reopening the file on disk.
pub fn analyze_audio_from_bytes(
    bytes: Vec<u8>,
    extension: Option<&str>,
    window_size: usize,
    overlap_size: usize,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<AnalysisResult>> {
    anyhow::ensure!(
        window_size >= 2 && window_size.is_multiple_of(2) && overlap_size < window_size,
        "Invalid analysis window/overlap"
    );
    let mut analyzer = Analyzer::new(window_size, overlap_size, cancel_token);

    let audio_desc = measure_time!("Analyzer", analyzer.process_bytes(bytes, extension))?;

    let Some(audio_desc) = audio_desc else {
        return Ok(None);
    };

    Ok(Some(build_analysis_result(
        audio_desc,
        window_size,
        overlap_size,
    )?))
}

#[derive(Debug, Clone, Copy)]
pub struct NormalizedAnalysisResult {
    pub stat: AudioStat,
    pub parameters: AnalysisParameter,
    pub raw: AnalysisResult,
    pub zcr: f32,
    pub energy: f32,
    pub spectral_centroid: f32,
    pub spectral_flatness: f32,
    pub spectral_flux: f32,
    pub spectral_slope: f32,
    pub spectral_rolloff: f32,
    pub spectral_spread: f32,
    pub spectral_skewness: f32,
    pub spectral_kurtosis: f32,
    pub chroma: [f32; 12],
}

pub fn normalize_analysis_result(result: &AnalysisResult) -> NormalizedAnalysisResult {
    // Define the ranges for each feature
    let max_spectral_centroid = (result.parameters.window_size / 2) as f32;
    let max_spectral_flatness = 1.0;
    let max_spectral_flux = 1.0;
    let max_spectral_slope = 1.0;
    let max_spectral_rolloff = crate::ANALYSIS_SAMPLE_RATE as f32 / 2.0;
    let max_spectral_spread = (result.parameters.window_size / 2) as f32;
    let max_spectral_skewness = 1.0;
    let max_spectral_kurtosis = 1.0;
    let max_chroma = 1.0;

    // Normalize each feature
    let normalized_zcr =
        result.zcr as f32 / result.parameters.window_size.saturating_sub(1).max(1) as f32;
    let normalized_energy = result.energy / result.parameters.window_size.max(1) as f32;
    let normalized_spectral_centroid = result.spectral_centroid / max_spectral_centroid;
    let normalized_spectral_flatness = result.spectral_flatness / max_spectral_flatness;
    let normalized_spectral_flux = result.spectral_flux / max_spectral_flux;
    let normalized_spectral_slope = result.spectral_slope / max_spectral_slope;
    let normalized_spectral_rolloff = result.spectral_rolloff / max_spectral_rolloff;
    let normalized_spectral_spread = result.spectral_spread / max_spectral_spread;
    let normalized_spectral_skewness = result.spectral_skewness / max_spectral_skewness;
    let normalized_spectral_kurtosis = result.spectral_kurtosis / max_spectral_kurtosis;

    // Normalize chromagram without heap allocation
    let normalized_chroma: [f32; 12] = result.chromagram.map(|x| x / max_chroma);

    // Create and return the normalized analysis result
    NormalizedAnalysisResult {
        stat: result.stat,
        parameters: result.parameters,
        raw: *result,
        zcr: normalized_zcr,
        energy: normalized_energy,
        spectral_centroid: normalized_spectral_centroid,
        spectral_flatness: normalized_spectral_flatness,
        spectral_flux: normalized_spectral_flux,
        spectral_slope: normalized_spectral_slope,
        spectral_rolloff: normalized_spectral_rolloff,
        spectral_spread: normalized_spectral_spread,
        spectral_skewness: normalized_spectral_skewness,
        spectral_kurtosis: normalized_spectral_kurtosis,
        chroma: normalized_chroma,
    }
}
