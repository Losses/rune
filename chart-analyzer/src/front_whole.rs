//! The front end as one whole-array pass, as the Python has it: every spectrogram held whole, the
//! medians taken over all of it. It is what `front` (which streams) must give bit for bit, so
//! it lives only in the tests, which compare the two with several block sizes.

use crate::front::{
    CHOP, CN, ChromaTimbre, EPS32, Front, HOP, N, PitchStage, SR, TIMBRE_BANDS, TIMBRE_COEFFS,
    band_ranges, energy_sums, hz_bin, is_flat, mean_f32, merged_bands, power_sums,
};
use crate::ndimage::{maximum_filter1d, median_filter1d};
use crate::np::{geomspace, hanning, pairwise_sum, round_half_even};
use crate::params::Params;
use realfft::RealFftPlanner;
use std::array;
use std::f64::consts::PI;

// The Python's numbers, written out here so that the streaming front end, which takes its from
// `Params::v1_frozen()`, is held to them.
const MEDIAN_SIZE: usize = 17;
const COMPRESSION: f32 = 1000.0;
const CHROMA_RANGE: (f64, f64) = (80.0, 5000.0);
const CHROMA_COMPRESSION: f32 = 100.0;
const TIMBRE_RANGE: (f64, f64) = (60.0, 10000.0);
const TIMBRE_FLOOR: f32 = 1e-8;
const LOUD_FLOOR: f32 = 1e-10;

/// A magnitude spectrogram, `frames` rows of `bins` values.
pub struct Spectrogram {
    pub frames: usize,
    pub bins: usize,
    pub data: Vec<f32>,
}

impl Spectrogram {
    pub fn row(&self, t: usize) -> &[f32] {
        &self.data[t * self.bins..(t + 1) * self.bins]
    }
}

/// `stft(x, n, hop)`: Hann-windowed spectra of frames centred every `hop` samples (the signal
/// padded by `n / 2` zeros each side), magnitudes divided by `n / 4`.
pub fn stft(x: &[f32], n: usize, hop: usize) -> Spectrogram {
    let frames = (x.len() + 1).div_ceil(hop);
    let bins = n / 2 + 1;
    let win: Vec<f32> = hanning(n).iter().map(|&w| w as f32).collect();
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n);
    let (mut input, mut output) = (fft.make_input_vec(), fft.make_output_vec());
    let mut scratch = fft.make_scratch_vec();
    let scale = (n / 4) as f32;
    let mut data = Vec::with_capacity(frames * bins);
    for t in 0..frames {
        let start = (t * hop) as isize - (n / 2) as isize;
        for (j, v) in input.iter_mut().enumerate() {
            let i = start + j as isize;
            let s = if i >= 0 && (i as usize) < x.len() {
                x[i as usize]
            } else {
                0.0
            };
            *v = (s * win[j]) as f64;
        }
        let done = fft.process_with_scratch(&mut input, &mut output, &mut scratch);
        debug_assert!(done.is_ok(), "the buffers are the plan's own");
        data.extend(output.iter().map(|c| c.norm() as f32 / scale));
    }
    Spectrogram { frames, bins, data }
}

/// from `lag` frames before, against the loudest of its neighbours then (Böck and Widmer 2013),
/// averaged over the band. The first `lag` frames are 0.
pub fn superflux(l: &Spectrogram, lo: f64, hi: f64, lag: usize) -> Vec<f64> {
    let (lo, hi) = (hz_bin(lo, N), hz_bin(hi, N));
    let width = hi - lo;
    let (mut buf, mut reference) = (Vec::new(), vec![0.0f32; width]);
    let mut out = vec![0.0; l.frames];
    for t in 0..l.frames.saturating_sub(lag) {
        maximum_filter1d(&l.row(t)[lo..hi], 3, &mut buf, &mut reference);
        let now = &l.row(t + lag)[lo..hi];
        let change: Vec<f32> = now
            .iter()
            .zip(&reference)
            .map(|(a, r)| (a - r).max(0.0))
            .collect();
        debug_assert_eq!(change.len(), width);
        out[t + lag] = mean_f32(&change);
    }
    out
}

/// `spectral_flux(L)`: the spectrum's raw change (over two frames) per frame, which `feel`
/// measures.
pub fn spectral_flux(l: &Spectrogram) -> Vec<f64> {
    let mut out = vec![0.0; l.frames];
    for (t, o) in out.iter_mut().enumerate().skip(2) {
        let change: Vec<f32> = l
            .row(t)
            .iter()
            .zip(l.row(t - 2))
            .map(|(a, b)| (a - b).max(0.0))
            .collect();
        *o = f64::from(pairwise_sum(&change));
    }
    out
}

/// What the HPSS pass leaves besides the log spectra.
struct Energies {
    p: Vec<f64>,
    h: Vec<f64>,
    low: Vec<f64>,
    mid: Vec<f64>,
    high: Vec<f64>,
    h_low: Vec<f64>,
    h_mid: Vec<f64>,
    h_high: Vec<f64>,
}

/// The median of each bin over `MEDIAN_SIZE` frames (the harmonic part stands out).
fn median_over_time(s: &Spectrogram) -> Spectrogram {
    let mut out = Spectrogram {
        frames: s.frames,
        bins: s.bins,
        data: vec![0.0; s.data.len()],
    };
    let (mut col, mut res) = (vec![0.0f32; s.frames], vec![0.0f32; s.frames]);
    let (mut buf, mut sorted) = (Vec::new(), Vec::new());
    for b in 0..s.bins {
        for (c, v) in col.iter_mut().zip(s.data.iter().skip(b).step_by(s.bins)) {
            *c = *v;
        }
        median_filter1d(&col, MEDIAN_SIZE, &mut buf, &mut sorted, &mut res);
        for (o, v) in out.data.iter_mut().skip(b).step_by(s.bins).zip(&res) {
            *o = *v;
        }
    }
    out
}

/// The median over `MEDIAN_SIZE` bins of each frame (the percussive part stands out).
fn median_over_bins(s: &Spectrogram) -> Spectrogram {
    let mut out = Spectrogram {
        frames: s.frames,
        bins: s.bins,
        data: vec![0.0; s.data.len()],
    };
    let (mut buf, mut sorted) = (Vec::new(), Vec::new());
    for t in 0..s.frames {
        let range = t * s.bins..(t + 1) * s.bins;
        median_filter1d(
            s.row(t),
            MEDIAN_SIZE,
            &mut buf,
            &mut sorted,
            &mut out.data[range],
        );
    }
    out
}

/// Harmonic/percussive separation (Fitzgerald 2010) and the log spectra, in place: `s` becomes
/// `L = log1p(1000 S)`, the returned two `LP` and `LH` of the percussive and harmonic parts
/// (the Python's `L, LP, LH`), with the energies of the parts.
fn hpss(mut s: Spectrogram, compression: f32) -> (Spectrogram, Spectrogram, Spectrogram, Energies) {
    let mut hm = median_over_time(&s);
    let mut pm = median_over_bins(&s);
    let bins = s.bins;
    let mut e = Energies {
        p: vec![0.0; s.frames],
        h: vec![0.0; s.frames],
        low: vec![0.0; s.frames],
        mid: vec![0.0; s.frames],
        high: vec![0.0; s.frames],
        h_low: vec![0.0; s.frames],
        h_mid: vec![0.0; s.frames],
        h_high: vec![0.0; s.frames],
    };
    for t in 0..s.frames {
        let (mut energy_p, mut energy_h) = (vec![0.0f32; bins], vec![0.0f32; bins]);
        for b in 0..bins {
            let i = t * bins + b;
            let (v, h2, p2) = (s.data[i], hm.data[i] * hm.data[i], pm.data[i] * pm.data[i]);
            let mask = h2 / (h2 + p2 + EPS32);
            let (h, p) = (v * mask, v * (1.0 - mask));
            (energy_p[b], energy_h[b]) = (p * p, h * h);
            s.data[i] = (compression * v).ln_1p();
            hm.data[i] = (compression * h).ln_1p();
            pm.data[i] = (compression * p).ln_1p();
        }
        [
            e.p[t],
            e.h[t],
            e.low[t],
            e.mid[t],
            e.high[t],
            e.h_low[t],
            e.h_mid[t],
            e.h_high[t],
        ] = energy_sums(
            &energy_p,
            &energy_h,
            [hz_bin(160.0, N), hz_bin(4000.0, N), hz_bin(5000.0, N)],
        );
    }
    (s, pm, hm, e)
}

/// the loudness (dB) and the centroid (Hz).
pub fn chroma_timbre(c: &Spectrogram, flat: &[bool], chroma_compression: f32) -> ChromaTimbre {
    let f: Vec<f64> = (0..c.bins).map(|i| (i * SR) as f64 / CN as f64).collect();
    // The pitch class of the bins that vote, MIDI number mod 12.
    let pitch_class: Vec<Option<usize>> = f
        .iter()
        .map(|&hz| {
            (CHROMA_RANGE.0..=CHROMA_RANGE.1).contains(&hz).then(|| {
                (round_half_even(12.0 * (hz / 440.0).log2() + 69.0) as i64).rem_euclid(12) as usize
            })
        })
        .collect();
    let edges = geomspace(TIMBRE_RANGE.0, TIMBRE_RANGE.1, TIMBRE_BANDS + 1);
    let band_of: Vec<Option<usize>> = f
        .iter()
        .map(|&hz| (0..TIMBRE_BANDS).find(|&k| hz >= edges[k] && hz < edges[k + 1]))
        .collect();
    let bands = band_ranges(&band_of);
    let dct: Vec<Vec<f64>> = (1..=TIMBRE_COEFFS)
        .map(|j| {
            (0..TIMBRE_BANDS)
                .map(|k| (PI / 24.0 * (k as f64 + 0.5) * j as f64).cos())
                .collect()
        })
        .collect();
    let mut out = ChromaTimbre {
        chroma: Vec::with_capacity(c.frames),
        timbre: Vec::with_capacity(c.frames),
        loud: Vec::with_capacity(c.frames),
        cent: Vec::with_capacity(c.frames),
        dominant_pitch: Vec::with_capacity(c.frames),
        dominant_octave: Vec::with_capacity(c.frames),
        band6: Vec::with_capacity(c.frames),
        band12: Vec::with_capacity(c.frames),
    };
    let pitch_stage = PitchStage::new(&pitch_class, &f, &Params::v1_frozen());
    for (t, &flat_t) in flat.iter().enumerate().take(c.frames) {
        let mut chroma = [0.0f64; 12];
        for (b, &v) in c.row(t).iter().enumerate() {
            if let Some(pc) = pitch_class[b] {
                chroma[pc] += f64::from((chroma_compression * (v * v)).ln_1p());
            }
        }
        let (total, weighted, bands_t) = power_sums(c.row(t), &f, &bands);
        let chroma = chroma.map(|v| v as f32);
        let norm = chroma
            .iter()
            .map(|&v| f64::from(v) * f64::from(v))
            .sum::<f64>()
            .sqrt();
        let norm = (norm as f32 + EPS32) as f64;
        let chroma = chroma.map(|v| (v / norm as f32) as f64);
        // The whole-array way: the powers of the row are made again here, not kept from the sums.
        let pw: Vec<f32> = c.row(t).iter().map(|&v| v * v).collect();
        let (pitch, octave) = pitch_stage.frame(&pw, total, &chroma, flat_t);
        out.dominant_pitch.push(pitch);
        out.dominant_octave.push(octave);
        let (band6, band12) = merged_bands(&bands_t);
        out.band6.push(band6);
        out.band12.push(band12);
        out.chroma.push(chroma);
        let log_bands = bands_t.map(|v| (v + TIMBRE_FLOOR).ln());
        out.timbre.push(array::from_fn(|j| {
            log_bands
                .iter()
                .zip(&dct[j])
                .map(|(&l, w)| f64::from(l) * w)
                .sum()
        }));
        out.loud
            .push(f64::from(10.0 * (total + LOUD_FLOOR).log10()));
        out.cent.push(weighted / f64::from(total + EPS32));
    }
    out
}

/// The K-weighted mean square of each of `frames` coarse frames, by index arithmetic over the
/// whole signal (frame `t` holds the samples `t * CHOP - CHOP / 2 ..< t * CHOP + CHOP / 2`) and a
/// filter run over all of it at once, not through `KPower`'s stages.
pub fn k_power(x: &[f32], frames: usize) -> Vec<f64> {
    let mut filter = crate::loudness::KWeighting::new(SR as f64);
    let y: Vec<f64> = x.iter().map(|&s| filter.process(f64::from(s))).collect();
    let out: Vec<f64> = (0..frames)
        .map(|t| {
            let (lo, hi) = (
                (t * CHOP).saturating_sub(CHOP / 2),
                (t * CHOP + CHOP / 2).min(y.len()),
            );
            if lo >= hi {
                return 0.0;
            }
            y[lo..hi].iter().map(|v| v * v).sum::<f64>() / (hi - lo) as f64
        })
        .collect();
    out
}

/// Per frame of `stft(x, n, hop)`: whether the song's own samples under it are all one value.
pub fn flat_frames(x: &[f32], n: usize, hop: usize) -> Vec<bool> {
    (0..(x.len() + 1).div_ceil(hop))
        .map(|t| {
            let start = (t * hop) as isize - (n / 2) as isize;
            let (lo, hi) = (start.max(0) as usize, (start + n as isize).max(0) as usize);
            is_flat(&x[lo.min(x.len())..hi.min(x.len())])
        })
        .collect()
}

/// The four front-end knobs, so that a test can run the whole-array front end on
/// values other than the Python's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrontKnobs {
    pub compression: f32,
    pub chroma_compression: f32,
    pub raw_mid_lag: usize,
    pub raw_harmonic_lag: usize,
}

impl FrontKnobs {
    /// The knobs `params` sets.
    pub fn of(params: &Params) -> FrontKnobs {
        FrontKnobs {
            compression: params.compression,
            chroma_compression: params.chroma_compression,
            raw_mid_lag: params.raw_mid.lag,
            raw_harmonic_lag: params.raw_harmonic.lag,
        }
    }
}

/// `front(x)` of the Python.
pub fn front_whole(x: &[f32]) -> Front {
    front_whole_with(
        x,
        &FrontKnobs {
            compression: COMPRESSION,
            chroma_compression: CHROMA_COMPRESSION,
            raw_mid_lag: 2,
            raw_harmonic_lag: 4,
        },
    )
}

/// `front(x)` with `knobs` in place of the Python's four numbers.
pub fn front_whole_with(x: &[f32], knobs: &FrontKnobs) -> Front {
    let s = stft(x, N, HOP);
    let (l, lp, lh, e) = hpss(s, knobs.compression);
    let coarse = chroma_timbre(
        &stft(x, CN, CHOP),
        &flat_frames(x, CN, CHOP),
        knobs.chroma_compression,
    );
    // The K-weighted power, whole: one pass over the song, the frames' sums taken per sample.
    let k_power = k_power(x, coarse.loud.len());
    Front {
        samples: x.len(),
        raw_low: superflux(&lp, 30.0, 160.0, 2),
        raw_mid: superflux(&lp, 160.0, 4000.0, knobs.raw_mid_lag),
        raw_high: superflux(&lp, 5000.0, 11000.0, 2),
        raw_harmonic: superflux(&lh, 250.0, 5000.0, knobs.raw_harmonic_lag),
        band_low: superflux(&l, 30.0, 160.0, 2),
        band_mid: superflux(&l, 160.0, 4000.0, 2),
        band_high: superflux(&l, 5000.0, 11000.0, 2),
        flux: spectral_flux(&l),
        chroma: coarse.chroma,
        timbre: coarse.timbre,
        loud: coarse.loud,
        cent: coarse.cent,
        k_power,
        energy_p: e.p,
        energy_h: e.h,
        share_low: e.low,
        share_mid: e.mid,
        share_high: e.high,
        h_low: e.h_low,
        h_mid: e.h_mid,
        h_high: e.h_high,
        dominant_pitch: coarse.dominant_pitch,
        dominant_octave: coarse.dominant_octave,
        band6: coarse.band6,
        band12: coarse.band12,
    }
}

/// The harmonic part's magnitudes `h = v * mask` of every frame (the spectrogram's own scale,
/// magnitudes divided by `n / 4`), as `hpss` forms them before the log: what the diagnostics'
/// SuperFlux over the harmonic part reads.
pub fn harmonic_magnitudes(x: &[f32]) -> Spectrogram {
    let s = stft(x, N, HOP);
    let hm = median_over_time(&s);
    let pm = median_over_bins(&s);
    let data = s
        .data
        .iter()
        .zip(hm.data.iter().zip(&pm.data))
        .map(|(&v, (&h, &p))| v * (h * h / (h * h + p * p + EPS32)))
        .collect();
    Spectrogram {
        frames: s.frames,
        bins: s.bins,
        data,
    }
}
