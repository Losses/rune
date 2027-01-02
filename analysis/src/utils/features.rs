use std::{
    collections::HashMap,
    f32,
    f32::consts::PI,
    sync::{Arc, OnceLock, PoisonError, RwLock},
};

use anyhow::{Result, bail};
use rustfft::num_complex::Complex;
use std::iter;

// Code refactored from:
// * https://github.com/meyda/meyda/ (MIT)
// * https://github.com/vail-systems/node-dct/ (MIT)

// Time-domain Features

pub fn rms(signal: &[f32]) -> f32 {
    if signal.is_empty() {
        return 0.0;
    }

    let mut rms: f32 = 0.0;
    for &value in signal.iter() {
        rms += value.powi(2);
    }

    rms /= signal.len() as f32;
    rms = rms.sqrt();

    rms
}

pub fn zcr(signal: &[f32]) -> usize {
    if signal.is_empty() {
        return 0;
    }

    let mut zcr = 0;
    for i in 1..signal.len() {
        if (signal[i - 1] >= 0.0 && signal[i] < 0.0) || (signal[i - 1] < 0.0 && signal[i] >= 0.0) {
            zcr += 1;
        }
    }

    zcr
}

pub fn energy(signal: &[f32]) -> f32 {
    if signal.is_empty() {
        return 0.0;
    }

    let mut energy = 0.0;
    for &value in signal.iter() {
        energy += value.abs().powi(2);
    }

    energy
}

// Spectral Features

pub fn amp_spectrum(complex_spectrum: &[Complex<f32>], buffer_size: usize) -> Vec<f32> {
    let mut amp_spectrum = vec![0.0; buffer_size / 2];
    for i in 0..buffer_size / 2 {
        amp_spectrum[i] = (complex_spectrum[i].re.powi(2) + complex_spectrum[i].im.powi(2)).sqrt();
    }
    amp_spectrum
}

pub fn mu(i: usize, amplitude_spect: &[f32]) -> f32 {
    let (mut numerator, mut denominator) = (0.0, 0.0);
    for (k, &amp) in amplitude_spect.iter().enumerate() {
        numerator += (k as f32).powi(i as i32) * amp.abs();
        denominator += amp;
    }
    if denominator > 0.0 {
        numerator / denominator
    } else {
        0.0
    }
}

pub fn spectral_centroid(amp_spectrum: &[f32]) -> f32 {
    mu(1, amp_spectrum)
}

pub fn spectral_flatness(amp_spectrum: &[f32]) -> f32 {
    let (mut numerator, mut denominator) = (0.0, 0.0);
    for &amp in amp_spectrum {
        numerator += amp.ln();
        denominator += amp;
    }
    if denominator > 0.0 {
        (numerator / amp_spectrum.len() as f32).exp() * amp_spectrum.len() as f32 / denominator
    } else {
        0.0
    }
}

pub fn spectral_flux(signal: &[f32], previous_signal: &[f32], buffer_size: usize) -> f32 {
    let mut sf = 0.0;
    for i in 0..buffer_size / 2 {
        sf += (signal[i] - previous_signal[i]).abs();
    }
    sf
}

pub fn spectral_flux_from_zero(signal: &[f32], buffer_size: usize) -> f32 {
    let mut sf = 0.0;
    for &amp in &signal[..buffer_size / 2] {
        sf += amp.abs();
    }
    sf
}

pub fn spectral_slope(amp_spectrum: &[f32], sample_rate: f32, buffer_size: usize) -> f32 {
    let (mut amp_sum, mut freq_sum, mut pow_freq_sum, mut amp_freq_sum) = (0.0, 0.0, 0.0, 0.0);

    for (i, &amp) in amp_spectrum.iter().enumerate() {
        amp_sum += amp;
        let cur_freq = (i as f32 * sample_rate) / buffer_size as f32;
        pow_freq_sum += cur_freq * cur_freq;
        freq_sum += cur_freq;
        amp_freq_sum += cur_freq * amp;
    }

    let n = amp_spectrum.len() as f32;
    let denominator = amp_sum * (n * pow_freq_sum - freq_sum.powi(2));
    if denominator > 0.0 {
        (n * amp_freq_sum - freq_sum * amp_sum) / denominator
    } else {
        0.0
    }
}

/// First bin containing 99% of the cumulative amplitude (Nyquist excluded).
pub fn spectral_rolloff(amp_spectrum: &[f32], sample_rate: f32) -> f32 {
    let total: f32 = amp_spectrum.iter().sum();
    if total <= 0.0 || amp_spectrum.is_empty() {
        return 0.0;
    }
    let threshold = 0.99 * total;
    let bin_hz = sample_rate / (2 * amp_spectrum.len()) as f32;
    let mut sum = 0.0;
    for (i, amp) in amp_spectrum.iter().enumerate() {
        sum += amp;
        if sum >= threshold {
            return i as f32 * bin_hz;
        }
    }
    (amp_spectrum.len() - 1) as f32 * bin_hz
}

fn central_moments(spectrum: &[f32]) -> (f64, f64, f64) {
    let weight: f64 = spectrum.iter().map(|&x| x as f64).sum();
    if weight <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let mean = spectrum
        .iter()
        .enumerate()
        .map(|(i, &x)| i as f64 * x as f64)
        .sum::<f64>()
        / weight;
    let mut moments = (0.0, 0.0, 0.0);
    for (i, &x) in spectrum.iter().enumerate() {
        let d = i as f64 - mean;
        moments.0 += x as f64 * d.powi(2);
        moments.1 += x as f64 * d.powi(3);
        moments.2 += x as f64 * d.powi(4);
    }
    (moments.0 / weight, moments.1 / weight, moments.2 / weight)
}

pub fn spectral_shape_moments(spectrum: &[f32]) -> (f32, f32, f32) {
    let (variance, third, fourth) = central_moments(spectrum);
    let spread = variance.sqrt() as f32;
    if variance > 0.0 {
        let skewness = (third / variance.powf(1.5)) as f32;
        let kurtosis = (fourth / variance.powi(2)) as f32;
        (spread, skewness, kurtosis)
    } else {
        (spread, 0.0, 0.0)
    }
}

pub fn spectral_spread(spectrum: &[f32]) -> f32 {
    central_moments(spectrum).0.sqrt() as f32
}

pub fn spectral_skewness(spectrum: &[f32]) -> f32 {
    let (variance, third, _) = central_moments(spectrum);
    if variance > 0.0 {
        (third / variance.powf(1.5)) as f32
    } else {
        0.0
    }
}

pub fn spectral_kurtosis(spectrum: &[f32]) -> f32 {
    let (variance, _, fourth) = central_moments(spectrum);
    if variance > 0.0 {
        (fourth / variance.powi(2)) as f32
    } else {
        0.0
    }
}

pub fn chroma_into(amp_spectrum: &[f32], chroma_filter_bank: &[Vec<f32>], out: &mut [f32]) {
    let mut max_val = 0.0_f32;
    for (slot, row) in out.iter_mut().zip(chroma_filter_bank.iter()) {
        let sum: f32 = row.iter().zip(amp_spectrum).map(|(&r, &a)| r * a).sum();
        *slot = sum;
        if sum > max_val {
            max_val = sum;
        }
    }
    if max_val != 0.0 {
        for v in out.iter_mut() {
            *v /= max_val;
        }
    }
}

pub fn chroma(amp_spectrum: &[f32], chroma_filter_bank: &[Vec<f32>]) -> Vec<f32> {
    let mut chromagram = vec![0.0_f32; chroma_filter_bank.len()];
    chroma_into(amp_spectrum, chroma_filter_bank, &mut chromagram);
    chromagram
}

pub fn hz_to_octaves(freq: f32, a440: f32) -> f32 {
    (freq / a440).log2() + 4.0
}

pub fn normalize_by_column(matrix: Vec<Vec<f32>>) -> Vec<Vec<f32>> {
    if matrix.is_empty() || matrix[0].is_empty() {
        return matrix;
    }
    let num_cols = matrix[0].len();
    let mut col_sums = vec![0.0; num_cols];

    for row in &matrix {
        for (j, &val) in row.iter().enumerate() {
            col_sums[j] += val;
        }
    }

    matrix
        .into_iter()
        .map(|row| {
            row.into_iter()
                .enumerate()
                .map(|(j, val)| {
                    if col_sums[j] != 0.0 {
                        val / col_sums[j]
                    } else {
                        0.0
                    }
                })
                .collect()
        })
        .collect()
}

pub fn create_chroma_filter_bank(
    num_filters: usize,
    sample_rate: f32,
    buffer_size: usize,
    center_octave: f32,
    octave_width: f32,
    base_c: bool,
    a440: f32,
) -> Vec<Vec<f32>> {
    if num_filters == 0 || buffer_size < 2 || sample_rate <= 0.0 || a440 <= 0.0 {
        return Vec::new();
    }
    let num_output_bins = buffer_size / 2 + 1;
    let mut frequency_bins: Vec<f32> = (0..buffer_size)
        .map(|i| {
            num_filters as f32 * hz_to_octaves((sample_rate * i as f32) / buffer_size as f32, a440)
        })
        .collect();

    frequency_bins[0] = frequency_bins[1] - 1.5 * num_filters as f32;

    let bin_width_bins: Vec<f32> = frequency_bins
        .windows(2)
        .map(|w| (w[1] - w[0]).max(1.0))
        .chain(iter::once(1.0))
        .collect();

    let half_num_filters = (num_filters / 2) as isize;
    let filter_peaks: Vec<Vec<f32>> = (0..num_filters)
        .map(|i| {
            frequency_bins
                .iter()
                .map(|&frq| {
                    ((10.0 * num_filters as f32 + half_num_filters as f32 + frq - i as f32)
                        % num_filters as f32)
                        - half_num_filters as f32
                })
                .collect()
        })
        .collect();

    let mut weights: Vec<Vec<f32>> = filter_peaks
        .iter()
        .map(|row| {
            row.iter()
                .enumerate()
                .map(|(j, &val)| (-0.5 * (2.0 * val / bin_width_bins[j]).powi(2)).exp())
                .collect()
        })
        .collect();

    weights = normalize_by_column(weights);

    if octave_width > 0.0 {
        let octave_weights: Vec<f32> = frequency_bins
            .iter()
            .map(|&v| {
                (-0.5 * ((v / num_filters as f32 - center_octave) / octave_width).powi(2)).exp()
            })
            .collect();

        weights = weights
            .iter()
            .map(|row| {
                row.iter()
                    .enumerate()
                    .map(|(j, &cell)| cell * octave_weights[j])
                    .collect()
            })
            .collect();
    }

    if base_c {
        weights.rotate_left(3);
    }

    weights
        .into_iter()
        .map(|row| row.into_iter().take(num_output_bins).collect())
        .collect()
}

// Perceptual Features

pub struct BarkLoudness {
    pub specific: Vec<f32>,
    pub total: f32,
}

pub fn loudness(
    amp_spectrum: &[f32],
    bark_scale: &[f32],
    number_of_bark_bands: Option<usize>,
) -> Result<BarkLoudness> {
    let number_of_bark_bands = number_of_bark_bands.unwrap_or(24);

    if amp_spectrum.len() != bark_scale.len() {
        bail!(
            "ampSpectrum({}) and barkScale({}) must have the same length",
            amp_spectrum.len(),
            bark_scale.len()
        );
    }

    if number_of_bark_bands == 0 || amp_spectrum.is_empty() {
        return Ok(BarkLoudness {
            specific: vec![0.0; number_of_bark_bands],
            total: 0.0,
        });
    }

    let mut specific = vec![0.0; number_of_bark_bands];
    let normalised_spectrum = amp_spectrum;
    let mut bb_limits = vec![0; number_of_bark_bands + 1];

    let max_bark = bark_scale[normalised_spectrum.len() - 1];
    bb_limits[0] = 0;
    let mut current_band_end = max_bark / number_of_bark_bands as f32;
    let mut current_band = 1;

    for (i, &bark) in bark_scale
        .iter()
        .enumerate()
        .take(normalised_spectrum.len())
    {
        while current_band < number_of_bark_bands && bark > current_band_end {
            bb_limits[current_band] = i as i32;
            current_band += 1;
            current_band_end = (current_band as f32 * max_bark) / number_of_bark_bands as f32;
        }
    }

    bb_limits[number_of_bark_bands] = normalised_spectrum.len() as i32;

    // Process
    for i in 0..number_of_bark_bands {
        let mut sum = 0.0;
        for j in bb_limits[i]..bb_limits[i + 1] {
            sum += normalised_spectrum[j as usize];
        }

        specific[i] = sum.powf(0.23);
    }

    // Get total loudness
    let total: f32 = specific.iter().sum();

    Ok(BarkLoudness { specific, total })
}

pub fn perceptual_spread_from_loudness(loudness_value: &BarkLoudness) -> Result<f32> {
    // Find the maximum specific loudness
    let max_specific = loudness_value
        .specific
        .iter()
        .cloned()
        .fold(0.0_f32, f32::max);

    // Calculate the spread
    let spread = if loudness_value.total > 0.0 {
        ((loudness_value.total - max_specific) / loudness_value.total).powi(2)
    } else {
        0.0
    };

    Ok(spread)
}

#[allow(dead_code)]
pub fn perceptual_spread(amp_spectrum: &[f32], bark_scale: &[f32]) -> Result<f32> {
    let loudness_value = loudness(amp_spectrum, bark_scale, None)?;

    perceptual_spread_from_loudness(&loudness_value)
}

pub fn perceptual_sharpness_from_loudness(loudness_value: &BarkLoudness) -> Result<f32> {
    let spec = &loudness_value.specific;
    let mut output = 0.0;

    if loudness_value.total <= 0.0 {
        return Ok(0.0);
    }
    for (i, &specific) in spec.iter().enumerate() {
        let bark = i as f32 + 1.0;
        let weight = if i < 15 {
            1.0
        } else {
            0.066 * (0.171 * bark).exp()
        };
        output += bark * weight * specific;
    }
    output *= 0.11 / loudness_value.total;

    Ok(output)
}

#[allow(dead_code)]
pub fn perceptual_sharpness(amp_spectrum: &[f32], bark_scale: &[f32]) -> Result<f32> {
    let loudness_value = loudness(amp_spectrum, bark_scale, None)?;

    perceptual_sharpness_from_loudness(&loudness_value)
}

pub fn power_spectrum(amp_spectrum: &[f32]) -> Vec<f32> {
    if amp_spectrum.is_empty() {
        return [].to_vec();
    }

    let power_spectrum: Vec<f32> = amp_spectrum.iter().map(|&x| x.powi(2)).collect();
    power_spectrum
}

/// Sparse representation of a single triangular filter storing only its contiguous
/// non-zero slice starting at `start_bin`.
#[derive(Debug, Clone)]
pub struct SparseFilter {
    pub start_bin: usize,
    pub weights: Vec<f32>,
}

pub fn mel_bands_sparse(
    amp_spectrum: &[f32],
    mel_filter_bank: &[SparseFilter],
    buffer_size: usize,
) -> Result<Vec<f32>> {
    if amp_spectrum.is_empty() {
        bail!("Valid ampSpectrum is required to generate melBands");
    }
    if mel_filter_bank.is_empty() {
        bail!("Valid melFilterBank is required to generate melBands");
    }

    let pow_spec = power_spectrum(amp_spectrum);
    let max_bin = (buffer_size / 2).min(pow_spec.len());
    let mut logged_mel_bands = vec![0.0f32; mel_filter_bank.len()];

    for (i, filter) in mel_filter_bank.iter().enumerate() {
        let end = (filter.start_bin + filter.weights.len()).min(max_bin);
        if filter.start_bin < end {
            let mut sum = 0.0f32;
            let len = end - filter.start_bin;
            for (&w, &p) in filter.weights[..len]
                .iter()
                .zip(&pow_spec[filter.start_bin..end])
            {
                sum += w * p;
            }
            logged_mel_bands[i] = (sum + 1.0).ln();
        }
    }

    Ok(logged_mel_bands)
}

pub fn mel_bands(
    amp_spectrum: &[f32],
    mel_filter_bank: &[Vec<f32>],
    buffer_size: usize,
) -> Result<Vec<f32>> {
    if amp_spectrum.is_empty() {
        bail!("Valid ampSpectrum is required to generate melBands");
    }
    if mel_filter_bank.is_empty() {
        bail!("Valid melFilterBank is required to generate melBands");
    }

    let pow_spec = power_spectrum(amp_spectrum);
    let num_filters = mel_filter_bank.len();
    let mut logged_mel_bands = vec![0.0f32; num_filters];

    for (i, filter) in mel_filter_bank.iter().enumerate() {
        for (j, &value) in filter.iter().enumerate().take(buffer_size / 2) {
            logged_mel_bands[i] += value * pow_spec[j];
        }
        logged_mel_bands[i] = (logged_mel_bands[i] + 1.0).ln();
    }

    Ok(logged_mel_bands)
}

fn cached_dct_cosines(l: usize) -> Arc<[f32]> {
    static COS_MAP: OnceLock<RwLock<HashMap<usize, Arc<[f32]>>>> = OnceLock::new();
    let map = COS_MAP.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(cosines) = map.read().unwrap_or_else(PoisonError::into_inner).get(&l) {
        return Arc::clone(cosines);
    }
    let pi_n = PI / l as f32;
    let mut cosines = vec![0.0; l * l];
    for k in 0..l {
        for sample in 0..l {
            cosines[sample + k * l] = (pi_n * (sample as f32 + 0.5) * k as f32).cos();
        }
    }
    let cosines: Arc<[f32]> = cosines.into();
    let mut guard = map.write().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(guard.entry(l).or_insert(cosines))
}

pub fn dct(signal: &[f32], scale: Option<f32>) -> Vec<f32> {
    let l = signal.len();
    let scale = scale.unwrap_or(2.0);
    let cosines = cached_dct_cosines(l);

    let mut coefficients = vec![0.0; l];

    for (ix, coeff) in coefficients.iter_mut().enumerate() {
        *coeff = scale
            * signal
                .iter()
                .enumerate()
                .fold(0.0, |prev, (ix_, &cur)| prev + cur * cosines[ix_ + ix * l]);
    }

    coefficients
}

pub fn mfcc_sparse(
    amp_spectrum: &[f32],
    mel_filter_bank: &[SparseFilter],
    number_of_mfcc_coefficients: usize,
    buffer_size: usize,
) -> Result<Vec<f32>> {
    let number_of_mfcc_coefficients = number_of_mfcc_coefficients.clamp(1, 40).max(1);

    let num_filters = mel_filter_bank.len();
    if num_filters < number_of_mfcc_coefficients {
        bail!("Insufficient filter bank for requested number of coefficients");
    }

    let logged_mel_bands_array = mel_bands_sparse(amp_spectrum, mel_filter_bank, buffer_size)?;
    let mfccs = dct(&logged_mel_bands_array, None);

    Ok(mfccs
        .into_iter()
        .take(number_of_mfcc_coefficients)
        .collect())
}

pub fn mfcc(
    amp_spectrum: &[f32],
    mel_filter_bank: &[Vec<f32>],
    number_of_mfcc_coefficients: usize,
    buffer_size: usize,
) -> Result<Vec<f32>> {
    let number_of_mfcc_coefficients = number_of_mfcc_coefficients.clamp(1, 40).max(1);

    let num_filters = mel_filter_bank.len();
    if num_filters < number_of_mfcc_coefficients {
        bail!("Insufficient filter bank for requested number of coefficients");
    }

    let logged_mel_bands_array = mel_bands(amp_spectrum, mel_filter_bank, buffer_size)?;
    let mfccs = dct(&logged_mel_bands_array, None);

    Ok(mfccs
        .into_iter()
        .take(number_of_mfcc_coefficients)
        .collect())
}

pub fn create_bark_scale(length: usize, sample_rate: f32, buffer_size: usize) -> Vec<f32> {
    let mut bark_scale = vec![0.0; length];

    for (i, value) in bark_scale.iter_mut().enumerate() {
        let mut val = (i as f32 * sample_rate) / buffer_size as f32;
        val = 13.0 * (val / 1315.8).atan() + 3.5 * ((val / 7518.0).powi(2)).atan();
        *value = val;
    }

    bark_scale
}

pub fn create_mel_filter_bank(
    num_filters: usize,
    sample_rate: f32,
    buffer_size: usize,
) -> Vec<Vec<f32>> {
    let mut mel_values = vec![0.0; num_filters + 2];
    let mut mel_values_in_freq = vec![0.0; num_filters + 2];

    let lower_limit_freq = 0.0;
    let upper_limit_freq = sample_rate / 2.0;

    let lower_limit_mel = freq_to_mel(lower_limit_freq);
    let upper_limit_mel = freq_to_mel(upper_limit_freq);

    let range = upper_limit_mel - lower_limit_mel;
    let value_to_add = range / (num_filters + 1) as f32;

    let mut fft_bins_of_freq = vec![0; num_filters + 2];

    for i in 0..mel_values.len() {
        mel_values[i] = i as f32 * value_to_add;
        mel_values_in_freq[i] = mel_to_freq(mel_values[i]);
        fft_bins_of_freq[i] =
            ((buffer_size + 1) as f32 * mel_values_in_freq[i] / sample_rate).floor() as usize;
    }

    let mut filter_bank = vec![vec![0.0; buffer_size / 2 + 1]; num_filters];

    for j in 0..num_filters {
        let start = fft_bins_of_freq[j];
        let peak = fft_bins_of_freq[j + 1];
        let end = fft_bins_of_freq[j + 2];

        for (offset, cell) in filter_bank[j][start..peak].iter_mut().enumerate() {
            *cell = offset as f32 / (peak - start) as f32;
        }

        let fall = end - peak;
        for (offset, cell) in filter_bank[j][peak..end].iter_mut().enumerate() {
            *cell = (fall - offset) as f32 / fall as f32;
        }
    }

    filter_bank
}

pub fn create_sparse_mel_filter_bank(
    num_filters: usize,
    sample_rate: f32,
    buffer_size: usize,
) -> Vec<SparseFilter> {
    create_mel_filter_bank(num_filters, sample_rate, buffer_size)
        .into_iter()
        .map(|row| {
            let Some(first) = row.iter().position(|&w| w != 0.0) else {
                return SparseFilter {
                    start_bin: 0,
                    weights: Vec::new(),
                };
            };
            let last = row.iter().rposition(|&w| w != 0.0).unwrap_or(first);
            SparseFilter {
                start_bin: first,
                weights: row[first..=last].to_vec(),
            }
        })
        .collect()
}

fn freq_to_mel(freq: f32) -> f32 {
    2595.0 * (1.0 + freq / 700.0).log10()
}

fn mel_to_freq(mel: f32) -> f32 {
    700.0 * (10.0f32.powf(mel / 2595.0) - 1.0)
}

#[cfg(test)]
mod version_two_tests {

    use super::*;
    use std::f64::consts::PI as ConstsPI;

    #[test]
    fn dct_matches_independent_double_precision_reference() {
        for n in [1, 2, 13, 24] {
            let signal: Vec<f32> = (0..n).map(|i| (i as f32 * 0.3).sin() + 1.0).collect();
            let actual = dct(&signal, None);
            for (k, &value) in actual.iter().enumerate() {
                let expected: f64 = signal
                    .iter()
                    .enumerate()
                    .map(|(i, &x)| {
                        2.0 * x as f64 * (ConstsPI / n as f64 * (i as f64 + 0.5) * k as f64).cos()
                    })
                    .sum();
                assert!((value as f64 - expected).abs() < 0.0001);
            }
        }
        let constant = dct(&[1.0; 13], None);
        assert!((constant[0] - 26.0).abs() < 0.0001);
        assert!(constant[1..].iter().all(|x| x.abs() < 0.0001));
    }

    #[test]
    fn silence_and_single_bin_have_defined_features() {
        for bin in [None, Some(100)] {
            let mut spectrum = vec![0.0; 512];
            if let Some(i) = bin {
                spectrum[i] = 1.0;
            }
            assert_eq!(spectral_centroid(&spectrum), bin.unwrap_or(0) as f32);
            assert_eq!(
                spectral_rolloff(&spectrum, 11025.0),
                bin.unwrap_or(0) as f32 * 11025.0 / 1024.0
            );
            assert_eq!(spectral_spread(&spectrum), 0.0);
            assert_eq!(spectral_skewness(&spectrum), 0.0);
            assert_eq!(spectral_kurtosis(&spectrum), 0.0);
            assert!(spectral_flatness(&spectrum).is_finite());
            assert!(spectral_slope(&spectrum, 11025.0, 1024).is_finite());
            let loud = loudness(&spectrum, &create_bark_scale(512, 11025.0, 1024), None).unwrap();
            assert!(perceptual_spread_from_loudness(&loud).unwrap().is_finite());
            assert!(
                perceptual_sharpness_from_loudness(&loud)
                    .unwrap()
                    .is_finite()
            );
        }
    }
}
