//! Candidate onset functions, made for diagnostics only:
//! nothing in the analysis reads them, and the normal front end does not run them
//! ([`crate::front::FrontBuilder::with_candidates`] does).
//!
//! The curves are made frame by frame from the complex spectrum of each fine frame, as the
//! front end streams it: the stage keeps the last few frames it needs (the longest look-back is
//! the SuperFlux lag, a frame or two) and never the song's spectra. Each curve is the raw one,
//! one value per fine frame, unsmoothed and unscaled; the first frames that need a look-back are 0.
//!
//! - `superflux`: Böck and Widmer 2013, as the authors' reference implementation does it
//!   (`SuperFlux.py` of github.com/CPJKU/SuperFlux, the `Filter`, `Spectrogram` and `SpectralODF`
//!   classes): a triangular filterbank of 24 bands per octave, `log10(mul * X + add)`, then the sum
//!   over the bands of the positive change against the maximum of the three neighbouring bands
//!   `lag` frames before. The lag is derived from the window and the hop, as the reference does.
//! - `complex_domain`: Duxbury et al. 2003 and Bello et al. 2004, in the form of Dixon 2006: the
//!   sum over the bins of `|X(n) - X^(n)|`, where `X^(n) = |X(n-1)| exp(j (2 phi(n-1) - phi(n-2)))`
//!   is the value the spectrum would have if every bin kept its magnitude and its phase advance.
//! - `hfc`: Masri 1996, the high-frequency content `sum_k k |X(k)|^2`.
//! - `flux`: Dixon 2006, the L1 norm of the rectified difference of the magnitude spectrum with
//!   the frame before.

use realfft::num_complex::Complex;
use serde::Serialize;

use crate::front::EPS;
use crate::np::{round_half_even, std};

/// The committee's members, in the order the diagnostics keep them. `today` is
/// [`crate::back::onset_strength_with`]; the other four are made here.
pub const CANDIDATES: [&str; 5] = ["today", "superflux", "complex", "hfc", "flux"];

/// Bands per octave of SuperFlux's filterbank. Böck and Widmer 2013 and `SuperFlux.py:67`.
const FILTER_BANDS_PER_OCTAVE: usize = 24;
/// Lowest and highest frequency of the filterbank (Hz); the highest is cut to the Nyquist
/// frequency, as `SuperFlux.py:82` does.
const FILTER_FMIN: f64 = 30.0;
const FILTER_FMAX: f64 = 17000.0;
/// The tuning pitch (Hz) the log-spaced band centres are aligned to (`SuperFlux.py:109`).
const FILTER_REFERENCE_HZ: f64 = 440.0;
/// `log10(LOG_MUL * X + LOG_ADD)` of SuperFlux's magnitudes (`SuperFlux.py:231`).
const LOG_MUL: f64 = 1.0;
const LOG_ADD: f64 = 1.0;
/// The window's height (as a share of its maximum) the lag is measured to (`SuperFlux.py:370`).
const DIFF_RATIO: f64 = 0.5;
/// How many neighbouring bands the maximum filter spans (`SuperFlux.py:370`).
const MAX_BANDS: usize = 3;

/// The raw candidate curves of a song, one value per fine frame.
#[derive(Clone, Debug, Default, Serialize)]
pub struct CandidateCurves {
    pub superflux: Vec<f64>,
    pub complex_domain: Vec<f64>,
    pub hfc: Vec<f64>,
    pub flux: Vec<f64>,
    /// SuperFlux over the HPSS harmonic part's magnitudes (made in `front`'s blocks, see
    /// [`crate::front::FrontBuilder::with_candidates`]); empty from a stage on its own.
    pub superflux_harmonic: Vec<f64>,
}

impl CandidateCurves {
    /// The four curves by name, in the order of `CANDIDATES[1..]`.
    pub fn named(&self) -> [(&'static str, &[f64]); 4] {
        [
            (CANDIDATES[1], &self.superflux),
            (CANDIDATES[2], &self.complex_domain),
            (CANDIDATES[3], &self.hfc),
            (CANDIDATES[4], &self.flux),
        ]
    }
}

/// `x` in units of its standard deviation, as `onset_strength` ends: the scale the beat DP is
/// given every candidate in.
pub fn unit_std(x: &[f64]) -> Vec<f64> {
    let s = std(x) + EPS;
    x.iter().map(|v| v / s).collect()
}

/// SuperFlux's log-spaced triangular filterbank (`Filter` of `SuperFlux.py`, not area
/// normalised): the band centres are `440 Hz * 2^(k / bands)`, one more either side of the range
/// as the outer corners, mapped to the nearest bin (rounded half to even), the repeated ones
/// dropped (at low frequencies the bins are wider than the bands) and those at or above
/// `num_fft_bins` too. Band `i` rises from the `i`-th bin to the `(i + 1)`-th and falls to the
/// `(i + 2)`-th.
pub struct LogFilterbank {
    /// Per band: its first bin and its weights from there on.
    bands: Vec<(usize, Vec<f64>)>,
}

impl LogFilterbank {
    /// The filterbank for the first `num_fft_bins` bins of a spectrum of sample rate `fs`.
    pub fn new(
        num_fft_bins: usize,
        fs: f64,
        bands_per_octave: usize,
        fmin: f64,
        fmax: f64,
    ) -> LogFilterbank {
        let fmax = fmax.min(fs / 2.0);
        let factor = 2f64.powf(1.0 / bands_per_octave as f64);
        let mut freqs = vec![FILTER_REFERENCE_HZ];
        let mut f = FILTER_REFERENCE_HZ;
        while f <= fmax {
            f *= factor;
            freqs.push(f);
        }
        f = FILTER_REFERENCE_HZ;
        while f >= fmin {
            f /= factor;
            freqs.push(f);
        }
        freqs.sort_by(f64::total_cmp);
        let bin_hz = (fs / 2.0) / num_fft_bins as f64;
        let mut bins: Vec<usize> = freqs
            .iter()
            .map(|&f| round_half_even(f / bin_hz).max(0.0) as usize)
            .collect();
        bins.dedup();
        bins.retain(|&b| b < num_fft_bins);
        let bands = bins
            .windows(3)
            .map(|w| {
                let (start, mid, stop) = (w[0], w[1], w[2]);
                let rising = (0..mid - start).map(|i| i as f64 / (mid - start) as f64);
                let falling = (0..stop - mid).map(|j| 1.0 - j as f64 / (stop - mid) as f64);
                (start, rising.chain(falling).collect())
            })
            .collect();
        LogFilterbank { bands }
    }

    /// How many bands there are.
    pub fn len(&self) -> usize {
        self.bands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bands.is_empty()
    }

    /// The bands' values for the magnitudes `mag` (`filterbank^T mag`).
    pub fn apply(&self, mag: &[f64], out: &mut Vec<f64>) {
        out.clear();
        out.extend(self.bands.iter().map(|(start, w)| {
            w.iter()
                .zip(&mag[*start..])
                .map(|(a, b)| a * b)
                .sum::<f64>()
        }));
    }
}

/// The number of frames SuperFlux looks back: the hops from the window's centre to its first
/// sample above `ratio` of its height, rounded half to even and at least 1
/// (`SpectralODF.__init__` of `SuperFlux.py`; madmom's `_diff_frames` in `spectrogram.py`).
pub fn diff_frames(window: &[f64], hop: usize, ratio: f64) -> usize {
    let first = window.iter().position(|&w| w > ratio).unwrap_or(0);
    let samples = window.len() as f64 / 2.0 - first as f64;
    (round_half_even(samples / hop as f64) as usize).max(1)
}

/// The unit phasor of `z`: 1 for 0, as `atan2(0, 0) = 0` gives.
fn phasor(z: Complex<f64>) -> Complex<f64> {
    let n = z.norm();
    if n > 0.0 {
        z / n
    } else {
        Complex::new(1.0, 0.0)
    }
}

/// SuperFlux over a stream of magnitude spectra: each frame's filtered, logged spectrum against
/// the widest of its neighbouring bands `lag` frames before. It is the candidate stage's
/// SuperFlux, and the stage `front` runs over the HPSS harmonic magnitudes.
pub struct SuperfluxStage {
    filterbank: LogFilterbank,
    /// The lag (frames) and the last `lag` frames' filtered, logged spectra.
    lag: usize,
    history: std::collections::VecDeque<Vec<f64>>,
    bands: Vec<f64>,
    out: Vec<f64>,
}

impl SuperfluxStage {
    /// A stage for spectra of an `n`-point window (Hann) with hop `hop` samples at `sr` Hz.
    pub fn new(n: usize, hop: usize, sr: usize) -> SuperfluxStage {
        let window = crate::np::hanning(n);
        SuperfluxStage {
            filterbank: LogFilterbank::new(
                n / 2,
                sr as f64,
                FILTER_BANDS_PER_OCTAVE,
                FILTER_FMIN,
                FILTER_FMAX,
            ),
            lag: diff_frames(&window, hop, DIFF_RATIO),
            history: Default::default(),
            bands: vec![],
            out: vec![],
        }
    }

    /// The lag in frames.
    pub fn lag(&self) -> usize {
        self.lag
    }

    /// Takes the next frame's magnitudes (the raw ones, as the FFT gives them).
    pub fn push(&mut self, mags: &[f64]) {
        self.filterbank.apply(mags, &mut self.bands);
        for v in &mut self.bands {
            *v = (LOG_MUL * *v + LOG_ADD).log10();
        }
        let superflux = if self.history.len() == self.lag {
            let before = &self.history[0];
            let half = MAX_BANDS / 2;
            (0..self.bands.len())
                .map(|b| {
                    let reach = before[b.saturating_sub(half)..(b + half + 1).min(before.len())]
                        .iter()
                        .copied()
                        .fold(f64::NEG_INFINITY, f64::max);
                    (self.bands[b] - reach).max(0.0)
                })
                .sum()
        } else {
            0.0
        };
        self.out.push(superflux);
        let spent = if self.history.len() == self.lag {
            self.history.pop_front()
        } else {
            None
        };
        let mut kept = spent.unwrap_or_default();
        kept.clone_from(&self.bands);
        self.history.push_back(kept);
    }

    /// The curve so far, one value per frame pushed.
    pub fn finish(self) -> Vec<f64> {
        self.out
    }
}

/// The candidate curves, made as the fine frames' spectra come.
pub struct CandidateStage {
    scale: f64,
    superflux: SuperfluxStage,
    mags: Vec<f64>,
    /// The scaled magnitudes of the last frame, and the spectra (scaled) of the last two.
    last_mag: Vec<f64>,
    spectra: [Vec<Complex<f64>>; 2],
    frames: usize,
    out: CandidateCurves,
}

impl CandidateStage {
    /// A stage for spectra of an `n`-point window (Hann) with hop `hop` samples at `sr` Hz.
    /// `scale` divides the magnitudes the flux, the HFC and the complex domain read (the
    /// SuperFlux filterbank reads the raw ones, as the reference does).
    pub fn new(n: usize, hop: usize, sr: usize, scale: f64) -> CandidateStage {
        CandidateStage {
            scale,
            superflux: SuperfluxStage::new(n, hop, sr),
            mags: vec![],
            last_mag: vec![],
            spectra: [vec![], vec![]],
            frames: 0,
            out: CandidateCurves::default(),
        }
    }

    /// The SuperFlux lag in frames.
    pub fn lag(&self) -> usize {
        self.superflux.lag()
    }

    /// Takes the next frame's spectrum (the FFT of the windowed frame, not scaled).
    pub fn push(&mut self, spectrum: &[Complex<f64>]) {
        self.mags.clear();
        self.mags.extend(spectrum.iter().map(|c| c.norm()));
        self.superflux.push(&self.mags);

        // Flux and HFC read the magnitudes in the units of sample amplitude.
        let s: Vec<f64> = self.mags.iter().map(|m| m / self.scale).collect();
        let flux = if self.frames >= 1 {
            s.iter()
                .zip(&self.last_mag)
                .map(|(a, b)| (a - b).max(0.0))
                .sum()
        } else {
            0.0
        };
        self.out.flux.push(flux);
        self.out
            .hfc
            .push(s.iter().enumerate().map(|(k, v)| k as f64 * v * v).sum());

        // Complex domain: the target is the last magnitude with the phase advanced by the last
        // advance, `|X1| u1^2 conj(u2)` for the unit phasors `u` of the two frames before.
        let x: Vec<Complex<f64>> = spectrum.iter().map(|c| c / self.scale).collect();
        let cd = if self.frames >= 2 {
            x.iter()
                .zip(&self.spectra[1])
                .zip(&self.spectra[0])
                .map(|((now, one), two)| {
                    let (u1, u2) = (phasor(*one), phasor(*two));
                    (now - u1 * u1 * u2.conj() * one.norm()).norm()
                })
                .sum()
        } else {
            0.0
        };
        self.out.complex_domain.push(cd);
        self.spectra.swap(0, 1);
        self.spectra[1] = x;
        self.last_mag = s;
        self.frames += 1;
    }

    /// The song is over: its curves.
    pub fn finish(mut self) -> CandidateCurves {
        self.out.superflux = self.superflux.finish();
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front::{HOP, N, SR, Stft};
    use std::f64::consts::TAU;

    /// A song with clicks, a gliding tone and noise (a deterministic LCG), `seconds` long.
    fn signal(seconds: f64) -> Vec<f32> {
        let n = (seconds * SR as f64) as usize;
        let mut state = 4242u32;
        (0..n)
            .map(|i| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                let t = i as f64 / SR as f64;
                let tone = (TAU * (300.0 + 200.0 * t) * t).sin() * (t * 2.0).sin().abs();
                let click = if i % 4000 < 30 { 0.7 } else { 0.0 };
                (0.2 * tone) as f32 + 0.03 * noise + click
            })
            .collect()
    }

    /// Every frame's spectrum of `x`, as the front end makes them.
    fn spectra(x: &[f32]) -> Vec<Vec<Complex<f64>>> {
        let mut stft = Stft::new(N, HOP);
        let mut rows = vec![];
        stft.push_complex(x, &mut |_, c| rows.push(c.to_vec()));
        stft.finish_complex(&mut |_, c| rows.push(c.to_vec()));
        rows
    }

    #[test]
    fn the_lag_follows_the_window_and_the_hop() {
        // 1024-sample Hann at hop 220: 256 samples from the centre to half height, 1.16 hops.
        assert_eq!(diff_frames(&crate::np::hanning(1024), 220, 0.5), 1);
        // The paper's 2048 samples at 200 fps (hop 220.5, taken as 220 here): 2.3 hops.
        assert_eq!(diff_frames(&crate::np::hanning(2048), 220, 0.5), 2);
    }

    #[test]
    fn the_filterbank_has_the_reference_shape() {
        let fb = LogFilterbank::new(512, 22050.0, 24, 30.0, 17000.0);
        // The reference `Filter` of `SuperFlux.py` makes 125 bands for 512 bins at 22050 Hz
        // (`ref/check_onsets.py` loads it: `Filter(512, 22050).filterbank.shape == (512, 125)`).
        assert_eq!(fb.len(), 125);
        let first = &fb.bands[0];
        assert_eq!(first.0, 1);
        // The weights of a band peak at 1 (not area normalised).
        assert!(
            fb.bands
                .iter()
                .all(|(_, w)| (w.iter().copied().fold(0.0, f64::max) - 1.0).abs() < 1e-12)
        );
    }

    /// The same four curves from a whole-array reading of the spectra, as the formulas are
    /// written in the module's doc.
    fn whole(rows: &[Vec<Complex<f64>>]) -> CandidateCurves {
        let scale = (N / 4) as f64;
        let fb = LogFilterbank::new(N / 2, SR as f64, 24, 30.0, 17000.0);
        let lag = diff_frames(&crate::np::hanning(N), HOP, 0.5);
        let mag: Vec<Vec<f64>> = rows
            .iter()
            .map(|r| r.iter().map(|c| c.norm()).collect())
            .collect();
        let mut logged: Vec<Vec<f64>> = vec![];
        for m in &mag {
            let mut b = vec![];
            fb.apply(m, &mut b);
            logged.push(b.iter().map(|v| (v + 1.0).log10()).collect());
        }
        let mut out = CandidateCurves::default();
        for t in 0..rows.len() {
            let sf = if t >= lag {
                (0..fb.len())
                    .map(|b| {
                        let lo = b.saturating_sub(1);
                        let hi = (b + 2).min(fb.len());
                        let m = logged[t - lag][lo..hi]
                            .iter()
                            .fold(f64::NEG_INFINITY, |a, &v| a.max(v));
                        (logged[t][b] - m).max(0.0)
                    })
                    .sum()
            } else {
                0.0
            };
            out.superflux.push(sf);
            out.flux.push(if t >= 1 {
                mag[t]
                    .iter()
                    .zip(&mag[t - 1])
                    .map(|(a, b)| ((a - b) / scale).max(0.0))
                    .sum()
            } else {
                0.0
            });
            out.hfc.push(
                mag[t]
                    .iter()
                    .enumerate()
                    .map(|(k, m)| k as f64 * (m / scale).powi(2))
                    .sum(),
            );
            out.complex_domain.push(if t >= 2 {
                (0..rows[t].len())
                    .map(|k| {
                        let phase = 2.0 * rows[t - 1][k].arg() - rows[t - 2][k].arg();
                        let target = Complex::from_polar(mag[t - 1][k], phase);
                        ((rows[t][k] - target) / scale).norm()
                    })
                    .sum()
            } else {
                0.0
            });
        }
        out
    }

    fn close(a: &[f64], b: &[f64], what: &str) {
        assert_eq!(a.len(), b.len(), "{what}");
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            assert!(
                (x - y).abs() <= 1e-9 * (1.0 + x.abs().max(y.abs())),
                "{what} frame {i}: {x} against {y}"
            );
        }
    }

    #[test]
    fn the_streamed_curves_are_the_whole_array_ones() {
        let x = signal(3.0);
        let want = whole(&spectra(&x));
        let mut stage = CandidateStage::new(N, HOP, SR, (N / 4) as f64);
        assert_eq!(stage.lag(), 1);
        for row in spectra(&x) {
            stage.push(&row);
        }
        let got = stage.finish();
        close(&got.superflux, &want.superflux, "superflux");
        close(&got.complex_domain, &want.complex_domain, "complex");
        close(&got.hfc, &want.hfc, "hfc");
        close(&got.flux, &want.flux, "flux");
        // Something in every curve.
        for (name, c) in got.named() {
            assert!(c.iter().any(|&v| v > 0.0), "{name} is empty");
        }
    }

    #[test]
    fn the_front_end_gives_the_same_curves_for_any_push_size_and_the_same_front() {
        use crate::front::FrontBuilder;
        let x = signal(3.0);
        let params = crate::Params::default();
        let mut whole = FrontBuilder::with_candidates(256, &params);
        whole.push(&x);
        let (front, curves) = whole.finish_with_candidates();
        let curves = curves.expect("made with candidates");
        for chunk in [1, 137, 4099, 20000] {
            let mut b = FrontBuilder::with_candidates(7, &params);
            x.chunks(chunk).for_each(|p| b.push(p));
            let (f2, c2) = b.finish_with_candidates();
            let c2 = c2.expect("made with candidates");
            assert_eq!(curves.superflux, c2.superflux, "chunk {chunk}");
            assert_eq!(curves.complex_domain, c2.complex_domain, "chunk {chunk}");
            assert_eq!(curves.hfc, c2.hfc, "chunk {chunk}");
            assert_eq!(curves.flux, c2.flux, "chunk {chunk}");
            assert_eq!(f2.raw_low, front.raw_low);
        }
        // The candidates leave the front end alone, and a normal builder makes none.
        let mut plain = FrontBuilder::with_block(256);
        plain.push(&x);
        let (p, none) = plain.finish_with_candidates();
        assert!(none.is_none());
        assert_eq!(p.raw_harmonic, front.raw_harmonic);
        assert_eq!(p.flux, front.flux);
        assert_eq!(p.chroma, front.chroma);
        assert_eq!(curves.flux.len(), front.flux.len());
    }
}
