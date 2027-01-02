//! K-weighted loudness: the K-weighted mean square per
//! coarse frame, made as the samples stream in ([`KPower`], which `front` runs beside the other
//! stages), and from it the short-term loudness, the swell and the loudness range.
//!
//! K-weighting is the filter of ITU-R BS.1770-4: a high shelf and a high pass. The two biquads
//! are the coefficients of pyloudnorm's `DeMan` filter class, which re-derives them from the
//! analog prototype by the bilinear transform at any sample rate (here 22050 Hz). At this rate
//! the shelf is warped near the Nyquist frequency. The input is the mono mean of the channels
//! (`decode`), so an absolute LUFS here is not comparable with BS.1770's (which sums the
//! channels' powers); slopes and ranges do not depend on a constant offset.

use crate::front::{CFPS, CHOP, SR};
use std::f64::consts::PI;

/// The high shelf's gain (dB), Q and corner frequency (Hz) of pyloudnorm's `DeMan` class. This is
/// the K-weighting pre-filter of ITU-R BS.1770-4 as re-derived for any sample rate by De Man,
/// AES 145, 2018; the values are those of pyloudnorm's `DeMan` filter. The same holds for the
/// `HIGH_PASS_*` constants.
pub const SHELF_GAIN_DB: f64 = 3.99984385397;
pub const SHELF_Q: f64 = 0.7071752369554193;
pub const SHELF_HZ: f64 = 1681.974450955532;
/// The exponent that sets the shelf's mid gain (`Vb = Vh ^ this`) in the `DeMan` design.
pub const SHELF_MID_EXPONENT: f64 = 0.499666774155;
/// The high pass's Q and corner frequency (Hz) of the `DeMan` class.
pub const HIGH_PASS_Q: f64 = 0.5003270373253953;
pub const HIGH_PASS_HZ: f64 = 38.13547087613982;
/// The offset of BS.1770's loudness: `L = -0.691 + 10 log10(mean square)`.
pub const LUFS_OFFSET: f64 = -0.691;
/// The short-term loudness's window (s), EBU Tech 3341.
pub const SHORT_TERM_S: f64 = 3.0;
/// The absolute gate (LUFS), EBU Tech 3342; a loudness below it is read as this.
pub const FLOOR_LUFS: f64 = -70.0;
/// The loudness range's relative gate (LU below the gated mean), EBU Tech 3342.
pub const LRA_RELATIVE_GATE_LU: f64 = -20.0;
/// The momentary loudness's window (s), EBU Tech 3341 section 2.2.
pub const MOMENTARY_S: f64 = 0.4;
/// The time constant (s) of the exponential time weighting `S` of IEC 61672-1, which `silent_spans` uses.
pub const S_WEIGHTING_S: f64 = 1.0;
/// The loudness range's percentiles, EBU Tech 3342.
pub const LRA_LOW_PERCENTILE: f64 = 10.0;
pub const LRA_HIGH_PERCENTILE: f64 = 95.0;

/// One biquad in transposed direct form II, `f64` state and arithmetic (as `scipy.signal.lfilter`).
#[derive(Clone)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// `high_shelf_DeMan` of pyloudnorm at `rate` Hz.
fn shelf(rate: f64) -> Biquad {
    let k = (PI * SHELF_HZ / rate).tan();
    let vh = 10f64.powf(SHELF_GAIN_DB / 20.0);
    let vb = vh.powf(SHELF_MID_EXPONENT);
    let a0 = 1.0 + k / SHELF_Q + k * k;
    Biquad {
        b: [
            (vh + vb * k / SHELF_Q + k * k) / a0,
            2.0 * (k * k - vh) / a0,
            (vh - vb * k / SHELF_Q + k * k) / a0,
        ],
        a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / SHELF_Q + k * k) / a0],
        z: [0.0; 2],
    }
}

/// `high_pass_DeMan` of pyloudnorm at `rate` Hz.
fn high_pass(rate: f64) -> Biquad {
    let k = (PI * HIGH_PASS_HZ / rate).tan();
    let a0 = 1.0 + k / HIGH_PASS_Q + k * k;
    Biquad {
        b: [1.0, -2.0, 1.0],
        a: [
            2.0 * (k * k - 1.0) / a0,
            (1.0 - k / HIGH_PASS_Q + k * k) / a0,
        ],
        z: [0.0; 2],
    }
}

/// The K-weighting filter: the shelf, then the high pass.
#[derive(Clone)]
pub struct KWeighting {
    shelf: Biquad,
    high_pass: Biquad,
}

impl KWeighting {
    pub fn new(rate: f64) -> KWeighting {
        KWeighting {
            shelf: shelf(rate),
            high_pass: high_pass(rate),
        }
    }

    pub fn process(&mut self, x: f64) -> f64 {
        self.high_pass.process(self.shelf.process(x))
    }

    /// `acc` plus the squares of the K-weighted `x`, in order: the numbers of `process` one sample at a
    /// time (to rounding: the sums of a state update are grouped so that the one that waits for the
    /// output is last), with the state held in registers over the block (the live tracker's hot loop).
    pub fn add_squares(&mut self, x: &[f32], mut acc: f64) -> f64 {
        let (sb, sa, mut sz) = (self.shelf.b, self.shelf.a, self.shelf.z);
        let (hb, ha, mut hz) = (self.high_pass.b, self.high_pass.a, self.high_pass.z);
        for &v in x {
            let v = f64::from(v);
            let y = sb[0] * v + sz[0];
            sz[0] = (sb[1] * v + sz[1]) - sa[0] * y;
            sz[1] = sb[2] * v - sa[1] * y;
            let k = hb[0] * y + hz[0];
            hz[0] = (hb[1] * y + hz[1]) - ha[0] * k;
            hz[1] = hb[2] * y - ha[1] * k;
            acc += k * k;
        }
        self.shelf.z = sz;
        self.high_pass.z = hz;
        acc
    }
}

/// The K-weighted mean square of each coarse frame, made as the samples come: frame `t` is the
/// mean over the samples within half a hop of its centre `t * CHOP` (the first frame has half a
/// hop of them, the last what is left). It lies inside the frame's own window, so no frame has
/// heard past a cut. The result does not depend on how the samples are cut into pushes.
pub struct KPower {
    filter: KWeighting,
    /// Samples remaining in the current frame before flushing, and the sum and count so far.
    remaining: usize,
    sum: f64,
    count: usize,
    out: Vec<f64>,
}

impl Default for KPower {
    fn default() -> Self {
        Self::new()
    }
}

impl KPower {
    pub fn new() -> KPower {
        KPower {
            filter: KWeighting::new(SR as f64),
            remaining: CHOP - CHOP / 2,
            sum: 0.0,
            count: 0,
            out: Vec::new(),
        }
    }

    fn flush(&mut self) {
        if self.count > 0 {
            self.out.push(self.sum / self.count as f64);
        }
        self.sum = 0.0;
        self.count = 0;
    }

    /// The next samples of the song.
    pub fn push(&mut self, mut x: &[f32]) {
        if x.is_empty() {
            return;
        }
        let (sb, sa, mut sz) = (
            self.filter.shelf.b,
            self.filter.shelf.a,
            self.filter.shelf.z,
        );
        let (hb, ha, mut hz) = (
            self.filter.high_pass.b,
            self.filter.high_pass.a,
            self.filter.high_pass.z,
        );
        let mut sum = self.sum;
        let mut count = self.count;
        let mut remaining = self.remaining;
        while !x.is_empty() {
            if remaining == 0 {
                if count > 0 {
                    self.out.push(sum / count as f64);
                }
                sum = 0.0;
                count = 0;
                remaining = CHOP;
            }
            let take = x.len().min(remaining);
            let (chunk, rest) = x.split_at(take);
            for &s in chunk {
                let v = f64::from(s);
                let y = sb[0] * v + sz[0];
                sz[0] = sb[1] * v - sa[0] * y + sz[1];
                sz[1] = sb[2] * v - sa[1] * y;
                let k = hb[0] * y + hz[0];
                hz[0] = hb[1] * y - ha[0] * k + hz[1];
                hz[1] = hb[2] * y - ha[1] * k;
                sum += k * k;
            }
            count += take;
            remaining -= take;
            x = rest;
        }
        self.filter.shelf.z = sz;
        self.filter.high_pass.z = hz;
        self.sum = sum;
        self.count = count;
        self.remaining = remaining;
    }

    /// The song is over: the mean squares of the first `frames` frames (the coarse frames of the
    /// song, `ceil((samples + 1) / CHOP)`; the samples can reach one frame past them, which is
    /// dropped, or stop short of them, which is padded with 0).
    pub fn finish(mut self, frames: usize) -> Vec<f64> {
        self.flush();
        self.out.resize(frames, 0.0);
        self.out
    }
}

/// The K-weighted mean square under which a loudness is under the absolute gate ([`FLOOR_LUFS`]):
/// `10 ^ ((FLOOR_LUFS - LUFS_OFFSET) / 10)`, 1.17246530458e-7. A frame with less has no sound.
pub fn silent_power() -> f64 {
    10f64.powf((FLOOR_LUFS - LUFS_OFFSET) / 10.0)
}

/// A mean square as a loudness (LUFS), at least [`FLOOR_LUFS`].
pub fn lufs(mean_square: f64) -> f64 {
    if mean_square > 0.0 {
        (LUFS_OFFSET + 10.0 * mean_square.log10()).max(FLOOR_LUFS)
    } else {
        FLOOR_LUFS
    }
}

/// Half a window of `seconds` in frames; the window holds `2 * half + 1` frames, centred.
fn half_of(seconds: f64) -> usize {
    (seconds / 2.0 * CFPS).round() as usize
}

/// Half the short-term window in frames; the window holds `2 * half + 1` frames, centred.
fn half_window() -> usize {
    half_of(SHORT_TERM_S)
}

/// Cumulative sum of `k_power`, length `k_power.len() + 1` starting with `0.0`.
fn prefix_sum(k_power: &[f64]) -> Vec<f64> {
    let mut prefix = Vec::with_capacity(k_power.len() + 1);
    let mut acc = 0.0;
    prefix.push(acc);
    for &p in k_power {
        acc += p;
        prefix.push(acc);
    }
    prefix
}

/// The loudness (LUFS) at each coarse frame over the window of `2 * half + 1` frames centred on
/// it using a precomputed `prefix` sum from [`prefix_sum`].
fn windowed_from_prefix(prefix: &[f64], half: usize) -> Vec<f64> {
    let n = prefix.len().saturating_sub(1);
    (0..n)
        .map(|i| {
            let (lo, hi) = (i.saturating_sub(half), (i + half + 1).min(n));
            lufs((prefix[hi] - prefix[lo]) / (hi - lo) as f64)
        })
        .collect()
}

/// The loudness (LUFS) at each coarse frame over the window of `2 * half + 1` frames centred on
/// it, the part of the window outside the song left out; floored at [`FLOOR_LUFS`].
fn windowed(k_power: &[f64], half: usize) -> Vec<f64> {
    let prefix = prefix_sum(k_power);
    windowed_from_prefix(&prefix, half)
}

/// Compute both [`short_term`] and [`momentary`] loudness curves sharing a single prefix sum.
pub fn short_term_and_momentary(k_power: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let prefix = prefix_sum(k_power);
    let st = windowed_from_prefix(&prefix, half_window());
    let mo = windowed_from_prefix(&prefix, half_of(MOMENTARY_S));
    (st, mo)
}

/// The short-term loudness (LUFS) at each coarse frame, from the frames' K-weighted mean squares:
/// the mean square over the 3 s window centred on it, the part of the window outside the song
/// left out; floored at [`FLOOR_LUFS`].
pub fn short_term(k_power: &[f64]) -> Vec<f64> {
    windowed(k_power, half_window())
}

/// The momentary loudness (LUFS, EBU Tech 3341) at each coarse frame: the same window as
/// [`short_term`] made of [`MOMENTARY_S`], so the window holds `2 * 4 + 1` frames (0.45 s).
pub fn momentary(k_power: &[f64]) -> Vec<f64> {
    windowed(k_power, half_of(MOMENTARY_S))
}

/// What the song's loudness says about the song itself: its gate, which frames are above it, and
/// the silent spans (the chart's version 5 of the wire carries the spans).
#[derive(Debug, Clone, PartialEq)]
pub struct SongLoudness {
    /// The lowest loudness (LUFS) that counts as sound: the Tech 3342 relative gate of the gated
    /// short-term loudness, and at least the absolute gate ([`FLOOR_LUFS`]).
    pub gate: f64,
    /// Whether the momentary loudness of each frame is at or over the gate (and over the absolute
    /// gate): what is sound. All false where no frame is above the absolute gate.
    pub voiced: Vec<bool>,
    /// The spans of time, `[start, end)` in seconds, where the S-weighted power is at or under the gate.
    pub silent_spans: Vec<[f64; 2]>,
}

/// The song's loudness from precomputed `st` ([`short_term`]) and `momentary` ([`momentary`])
/// curves: `range_db` is how far under the gated mean the gate lies (20 LU, Tech 3342).
pub fn song_loudness_from_curves(
    k_power: &[f64],
    st: &[f64],
    momentary: &[f64],
    range_db: f64,
) -> SongLoudness {
    let n = k_power.len();
    let Some((relative, _)) = crate::operators::ebu_gated(st, range_db) else {
        return SongLoudness {
            gate: FLOOR_LUFS,
            voiced: vec![false; n],
            silent_spans: if n == 0 {
                vec![]
            } else {
                vec![[0.0, n as f64 / CFPS]]
            },
        };
    };
    let gate = relative.max(FLOOR_LUFS);
    SongLoudness {
        gate,
        voiced: momentary
            .iter()
            .map(|&l| l > FLOOR_LUFS && l >= gate)
            .collect(),
        silent_spans: silent_spans(k_power, gate),
    }
}

/// The song's loudness from the K-weighted mean squares of its coarse frames: `range_db` is how far
/// under the gated mean the gate lies (20 LU, Tech 3342).
pub fn song_loudness(k_power: &[f64], range_db: f64) -> SongLoudness {
    let (st, mo) = short_term_and_momentary(k_power);
    song_loudness_from_curves(k_power, &st, &mo, range_db)
}

/// The 10th percentile (Tech 3342's low percentile) of `curve` over the frames that are `voiced`;
/// 0 where none is. The chart's `loudness_p10`: on the scale of the curve the chart carries, so that
/// `audible` divides a loudness of that curve by it.
pub fn p10_of_voiced(curve: &[f64], voiced: &[bool]) -> f64 {
    let mut kept: Vec<f64> = curve
        .iter()
        .zip(voiced)
        .filter_map(|(&v, &on)| on.then_some(v))
        .collect();
    if kept.is_empty() {
        0.0
    } else {
        crate::np::percentile_in_place(&mut kept, LRA_LOW_PERCENTILE)
    }
}

/// The spans (seconds, `[start, end)`) where the S-weighted power of the song (IEC 61672-1: an
/// exponential mean of the squared signal with the time constant [`S_WEIGHTING_S`]) is at or under
/// `gate` (LUFS). The mean starts at the first frame's power, so a song that opens loud does not
/// open silent. A silence ends when the weighted power is over the gate again: the weighting
/// holds a sound for about as long as it takes to fall (4.34 dB per second) to the gate.
pub fn silent_spans(k_power: &[f64], gate: f64) -> Vec<[f64; 2]> {
    let mut spans: Vec<[f64; 2]> = vec![];
    let mut start: Option<usize> = None;
    let dt = 1.0 / CFPS;
    let alpha = 1.0 - (-dt / S_WEIGHTING_S).exp();
    let mut mean = k_power.first().copied().unwrap_or(0.0);
    for (i, &p) in k_power.iter().enumerate() {
        mean += alpha * (p - mean);
        let quiet = lufs(mean) <= gate;
        match (quiet, start) {
            (true, None) => start = Some(i),
            (false, Some(a)) => {
                spans.push([a as f64 / CFPS, i as f64 / CFPS]);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(a) = start {
        spans.push([a as f64 / CFPS, k_power.len() as f64 / CFPS]);
    }
    spans
}

/// The exponential mean of the frames' mean squares with the time constant [`S_WEIGHTING_S`]
/// (IEC 61672-1's `S`): `m += alpha * (x - m)` with `alpha = 1 - exp(-dt / tau)` for the frames'
/// spacing `dt`, so that the weighting is the same at any frame rate. It starts at the first
/// frame's value.
pub fn s_weighted(k_power: &[f64]) -> Vec<f64> {
    s_weighted_at(k_power, 1.0 / CFPS)
}

/// [`s_weighted`] for frames `dt` seconds apart.
pub fn s_weighted_at(k_power: &[f64], dt: f64) -> Vec<f64> {
    let alpha = 1.0 - (-dt / S_WEIGHTING_S).exp();
    let mut mean = k_power.first().copied().unwrap_or(0.0);
    k_power
        .iter()
        .map(|&p| {
            mean += alpha * (p - mean);
            mean
        })
        .collect()
}

/// The loudness of each section above the song's gate, in LU: the K-weighted power mean over the
/// section's frames that are above the absolute gate, as a loudness, less `gate`; 0 for a section
/// with no such frame or under the gate. `sections` are `[start, end)` in seconds, `ctimes` the
/// frames' times and `momentary` their momentary loudness.
pub fn section_loudness_lu(
    k_power: &[f64],
    momentary: &[f64],
    ctimes: &[f64],
    sections: &[[f64; 2]],
    gate: f64,
) -> Vec<f64> {
    sections
        .iter()
        .map(|&[start, end]| {
            let (mut sum, mut count) = (0.0, 0usize);
            for c in 0..k_power.len().min(ctimes.len()).min(momentary.len()) {
                if ctimes[c] >= start && ctimes[c] < end && momentary[c] > FLOOR_LUFS {
                    sum += k_power[c];
                    count += 1;
                }
            }
            if count == 0 {
                0.0
            } else {
                (lufs(sum / count as f64) - gate).max(0.0)
            }
        })
        .collect()
}

/// The swell (LU per second): the short-term loudness 1.5 s ahead minus that 1.5 s back, over the
/// time between them; 0 where either is outside the song or at the floor.
pub fn swell(short_term: &[f64]) -> Vec<f64> {
    let n = short_term.len();
    let d = half_window();
    let seconds = 2.0 * d as f64 / CFPS;
    (0..n)
        .map(|i| {
            if i < d || i + d >= n {
                return 0.0;
            }
            let (ahead, back) = (short_term[i + d], short_term[i - d]);
            if ahead <= FLOOR_LUFS || back <= FLOOR_LUFS {
                0.0
            } else {
                (ahead - back) / seconds
            }
        })
        .collect()
}

/// The loudness range (LU) of the short-term loudness `ls`: EBU Tech 3342. The values above the
/// absolute gate are kept, then those at most 20 LU below their power mean; the range is the 95th
/// percentile minus the 10th of what is left. 0 when nothing is left.
pub fn loudness_range(ls: &[f64]) -> f64 {
    crate::operators::ebu_lra_and_percentiles(ls).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{LN_10, TAU};

    fn tone(hz: f64, amp: f64, seconds: f64) -> Vec<f32> {
        (0..(seconds * SR as f64) as usize)
            .map(|i| (amp * (TAU * hz * i as f64 / SR as f64).sin()) as f32)
            .collect()
    }

    fn power_of(x: &[f32]) -> f64 {
        let mut k = KPower::new();
        k.push(x);
        let p = k.finish((x.len() + 1).div_ceil(CHOP));
        // Skip the first second: the filters settle.
        let from = SR / CHOP;
        p[from..].iter().sum::<f64>() / (p.len() - from) as f64
    }

    /// `add_squares` is `process` one sample at a time, to rounding: the same sum of squares over
    /// a signal that is not a tone, cut into blocks of any size, and the same state after it.
    #[test]
    fn add_squares_is_process_one_sample_at_a_time_to_rounding() {
        // A chirp and a burst of noise from a fixed generator: all the bands, a changing level.
        let mut seed = 0x9e37_79b9_u32;
        let x: Vec<f32> = (0..SR * 2)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (f64::from(seed >> 8) / f64::from(1u32 << 24) - 0.5) * 0.2;
                let chirp = 0.4 * (TAU * (50.0 + 0.002 * i as f64) * i as f64 / SR as f64).sin();
                (noise + chirp) as f32
            })
            .collect();
        let mut one = KWeighting::new(SR as f64);
        let want: f64 = x.iter().map(|&v| one.process(f64::from(v)).powi(2)).sum();
        for block in [1, 7, 441, x.len()] {
            let mut many = KWeighting::new(SR as f64);
            let got = x.chunks(block).fold(0.0, |acc, c| many.add_squares(c, acc));
            assert!(
                (got - want).abs() <= 1e-9 * want,
                "block {block}: {got} against {want}"
            );
            // The state carries on: the next sample is the same in both.
            let next = (one.clone().process(0.3), many.process(0.3));
            assert!(
                (next.0 - next.1).abs() <= 1e-9 * next.0.abs().max(1e-3),
                "{next:?}"
            );
        }
    }

    #[test]
    fn k_weighting_has_its_known_gains() {
        // The curve of BS.1770: about -0.7 dB at 100 Hz of the shelf's gain missing, 0 dB near
        // 1 kHz (+0.7 dB), +4 dB at 10 kHz, and the high pass takes the bass off. Measured as the
        // gain of a sine in power, against the sine's own power amp^2/2.
        let gain_db = |hz: f64| 10.0 * (power_of(&tone(hz, 0.5, 4.0)) / 0.125).log10();
        let g1000 = gain_db(1000.0);
        assert!((g1000 - 0.7).abs() < 0.2, "1 kHz {g1000}");
        let g10000 = gain_db(10000.0);
        assert!((g10000 - 4.0).abs() < 1.0, "10 kHz {g10000}");
        let g20 = gain_db(20.0);
        assert!(g20 < -4.0, "20 Hz {g20}");
    }

    #[test]
    fn frames_do_not_depend_on_how_the_samples_are_pushed() {
        let x = tone(300.0, 0.3, 2.0);
        let frames = (x.len() + 1).div_ceil(CHOP);
        let mut whole = KPower::new();
        whole.push(&x);
        let whole = whole.finish(frames);
        for chunk in [1, 7, 551, 1102, 5000] {
            let mut k = KPower::new();
            x.chunks(chunk).for_each(|c| k.push(c));
            assert_eq!(k.finish(frames), whole, "chunk {chunk}");
        }
        assert_eq!(whole.len(), 41);
    }

    #[test]
    fn k_power_push_bit_exact_across_chunk_splits() {
        let mut seed = 0x1234_5678_u32;
        let x: Vec<f32> = (0..(CHOP * 5 + 37))
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (f64::from(seed >> 8) / f64::from(1u32 << 24) - 0.5) * 0.25;
                let tone = 0.35 * (TAU * 440.0 * i as f64 / SR as f64).sin();
                (noise + tone) as f32
            })
            .collect();
        let frames = (x.len() + 1).div_ceil(CHOP);

        // Reference: direct sample-by-sample formula using `(next + CHOP / 2) / CHOP`.
        let mut ref_filter = KWeighting::new(SR as f64);
        let mut ref_frame = 0usize;
        let mut ref_sum = 0.0f64;
        let mut ref_count = 0usize;
        let mut want = Vec::new();
        for (next, &s) in x.iter().enumerate() {
            let y = ref_filter.process(f64::from(s));
            let frame = (next + CHOP / 2) / CHOP;
            if frame != ref_frame {
                if ref_count > 0 {
                    want.push(ref_sum / ref_count as f64);
                }
                ref_sum = 0.0;
                ref_count = 0;
                ref_frame = frame;
            }
            ref_sum += y * y;
            ref_count += 1;
        }
        if ref_count > 0 {
            want.push(ref_sum / ref_count as f64);
        }
        want.resize(frames, 0.0);
        let want_bits: Vec<u64> = want.iter().map(|v| v.to_bits()).collect();

        for chunk in [1, 7, 1102, 4096] {
            let mut k = KPower::new();
            k.push(&[]);
            for c in x.chunks(chunk) {
                k.push(c);
                k.push(&[]);
            }
            let got = k.finish(frames);
            assert_eq!(got.len(), frames, "chunk {chunk} frame count");
            let got_bits: Vec<u64> = got.iter().map(|v| v.to_bits()).collect();
            assert_eq!(got_bits, want_bits, "chunk {chunk} bit mismatch");
        }

        // Exact first-frame boundary check: CHOP / 2 samples produces 1 frame without early flush.
        let mut boundary = KPower::new();
        boundary.push(&x[..CHOP / 2]);
        assert!(boundary.out.is_empty());
        assert_eq!(boundary.remaining, 0);
        boundary.push(&[]);
        assert!(boundary.out.is_empty());
        boundary.push(&x[CHOP / 2..CHOP / 2 + 1]);
        assert_eq!(boundary.out.len(), 1);
        assert_eq!(boundary.out[0].to_bits(), want_bits[0]);
    }

    #[test]
    fn a_steady_tone_reads_its_own_level_and_no_swell() {
        let x = tone(1000.0, 0.5, 20.0);
        let mut k = KPower::new();
        k.push(&x);
        let ls = short_term(&k.finish(x.len() / CHOP + 1));
        // 0.5 amplitude: mean square 0.125, plus the shelf's 0.7 dB at 1 kHz.
        let mid = ls[ls.len() / 2];
        let want = LUFS_OFFSET + 10.0 * 0.125f64.log10() + 0.7;
        assert!((mid - want).abs() < 0.3, "{mid} against {want}");
        assert!(swell(&ls).iter().all(|s| s.abs() < 0.01));
        assert!(loudness_range(&ls) < 0.1);
    }

    #[test]
    fn silence_is_at_the_floor_with_no_swell_and_no_range() {
        let ls = short_term(&[0.0; 200]);
        assert!(ls.iter().all(|&l| l == FLOOR_LUFS));
        assert!(swell(&ls).iter().all(|&s| s == 0.0));
        assert_eq!(loudness_range(&ls), 0.0);
        assert!(short_term(&[]).is_empty() && swell(&[]).is_empty());
    }

    #[test]
    fn the_range_gates_a_quiet_tail() {
        // 10 s at -23 LUFS and 10 s at -60 LUFS: the quiet half is more than 20 LU under the
        // power mean of the two, so it is gated out and the range is 0.
        let mut ls = vec![-23.0; 200];
        ls.extend(vec![-60.0; 200]);
        assert!(loudness_range(&ls) < 1e-9);
        // At -40 it is inside the gate: the range is 17 LU between the 10th and 95th percentile.
        let mut ls = vec![-23.0; 200];
        ls.extend(vec![-40.0; 200]);
        assert!((loudness_range(&ls) - 17.0).abs() < 1e-9);
    }

    /// A song of `parts`: `(seconds, mean square)` of each stretch, as K-weighted frame powers.
    fn frames(parts: &[(f64, f64)]) -> Vec<f64> {
        parts
            .iter()
            .flat_map(|&(s, p)| vec![p; (s * CFPS).round() as usize])
            .collect()
    }

    fn ms(lufs: f64) -> f64 {
        10f64.powf((lufs - LUFS_OFFSET) / 10.0)
    }

    #[test]
    fn the_absolute_gate_is_the_power_of_minus_70_lufs() {
        assert!((silent_power() / 1.17246530458e-7 - 1.0).abs() < 1e-9);
        assert_eq!(lufs(silent_power() * 0.999), FLOOR_LUFS);
        assert!(lufs(silent_power() * 1.001) > FLOOR_LUFS);
    }

    #[test]
    fn a_steady_song_reads_one_throughout_and_a_quiet_stretch_under_the_gate_reads_zero() {
        let steady = song_loudness(&frames(&[(30.0, ms(-23.0))]), 20.0);
        assert!(steady.voiced.iter().all(|&v| v));
        assert!(steady.silent_spans.is_empty());
        // 20 s at -23 LUFS then 20 s at -60 LUFS: the quiet stretch is over 20 LU under the power
        // mean of the two (-26), so it is not sound; the loud one is, away from the join.
        let two = song_loudness(&frames(&[(20.0, ms(-23.0)), (20.0, ms(-60.0))]), 20.0);
        let n = two.voiced.len();
        assert!(two.voiced[40..n / 2 - 40].iter().all(|&v| v));
        assert!(two.voiced[n / 2 + 40..].iter().all(|&v| !v));
        assert!(two.gate > -50.0 && two.gate < -40.0, "{}", two.gate);
        // A quiet stretch inside the gate is still sound.
        let three = song_loudness(&frames(&[(20.0, ms(-23.0)), (20.0, ms(-33.0))]), 20.0);
        assert!(three.voiced[three.voiced.len() - 60]);
    }

    #[test]
    fn no_frame_above_the_absolute_gate_reads_zero_and_is_one_silent_span() {
        let silent = song_loudness(&frames(&[(10.0, 0.0)]), 20.0);
        assert!(silent.voiced.iter().all(|&v| !v));
        assert_eq!(silent.gate, FLOOR_LUFS);
        assert_eq!(
            silent.silent_spans,
            vec![[0.0, silent.voiced.len() as f64 / CFPS]]
        );
        let empty = song_loudness(&[], 20.0);
        assert!(empty.voiced.is_empty() && empty.silent_spans.is_empty());
    }

    #[test]
    fn the_tenth_percentile_is_taken_over_the_voiced_frames_of_the_curve() {
        let curve = [0.0, 0.0, 0.2, 0.4, 0.6, 0.8, 1.0, 0.0];
        let voiced = [false, false, true, true, true, true, true, false];
        // Percentile 10 of 0.2..1.0 (5 values, linear): 0.2 + 0.4 * 0.2.
        assert!((p10_of_voiced(&curve, &voiced) - 0.28).abs() < 1e-12);
        assert_eq!(p10_of_voiced(&curve, &[false; 8]), 0.0);
    }

    #[test]
    fn conformance_the_momentary_window_is_four_tenths_of_a_second_to_a_frame() {
        // One frame of power in a silent song reads in the 9 frames around it.
        let mut k = vec![0.0; 40];
        k[20] = 9.0;
        let m = momentary(&k);
        let lit: Vec<usize> = (0..40).filter(|&i| m[i] > FLOOR_LUFS).collect();
        assert_eq!((lit[0], lit[lit.len() - 1]), (16, 24));
        assert!((m[20] - lufs(1.0)).abs() < 1e-9);
        assert!((9.0 / CFPS - MOMENTARY_S).abs() < 0.06);
    }

    #[test]
    fn the_s_weighting_falls_at_4_point_3_db_per_second() {
        // IEC 61672-1: time weighting S has the time constant 1 s, so a sound that stops decays
        // by 10 log10(e) = 4.34 dB each second. The test measures the decay of the weighting over
        // 10 s of silence after a long loud stretch, between 2 s and 5 s into it.
        let k = frames(&[(30.0, ms(-10.0)), (10.0, 0.0)]);
        let weighted = s_weighted(&k);
        let at = |s: f64| weighted[(30.0 * CFPS + s * CFPS).round() as usize];
        let per_second = 10.0 * (at(2.0) / at(5.0)).log10() / 3.0;
        assert!((per_second - 10.0 / LN_10).abs() < 0.02, "{per_second}");
        // And the weighting is exact to the frame: alpha is 1 - exp(-dt / tau).
        let one = s_weighted(&[0.0, 1.0]);
        assert!((one[1] - (1.0 - (-1.0 / (CFPS * S_WEIGHTING_S)).exp())).abs() < 1e-15);
    }

    #[test]
    fn a_silent_span_opens_when_the_weighted_power_falls_to_the_gate() {
        // 30 s at -23 LUFS then 20 s of silence: the gate is 20 LU under the power mean over the
        // frames above -70 LUFS (here -23), so -43 LUFS, and the span opens as the weighting has
        // fallen 20 dB, 20 / 4.34 = 4.6 s after the sound stops; it runs to the end.
        let k = frames(&[(30.0, ms(-23.0)), (20.0, 0.0)]);
        let loudness = song_loudness(&k, 20.0);
        let [start, end] = loudness.silent_spans[0];
        assert_eq!(loudness.silent_spans.len(), 1);
        assert!((start - 30.0 - 4.6).abs() < 0.3, "{start}");
        assert!((end - k.len() as f64 / CFPS).abs() < 1e-9);
        // A song that opens loud does not open silent.
        assert!(loudness.silent_spans[0][0] > 0.0);
    }

    #[test]
    fn a_sections_loudness_is_its_gated_power_over_the_song_gate() {
        let k = frames(&[(20.0, ms(-23.0)), (20.0, ms(-33.0)), (10.0, 0.0)]);
        let loudness = song_loudness(&k, 20.0);
        let ctimes: Vec<f64> = (0..k.len()).map(|i| i as f64 / CFPS).collect();
        let m = momentary(&k);
        let lu = section_loudness_lu(
            &k,
            &m,
            &ctimes,
            &[[1.0, 19.0], [21.0, 39.0], [41.0, 49.0]],
            loudness.gate,
        );
        assert!((lu[0] - lu[1] - 10.0).abs() < 0.2, "{lu:?}");
        assert!((lu[0] - (-23.0 - loudness.gate)).abs() < 0.2);
        assert_eq!(lu[2], 0.0);
    }

    #[test]
    fn shared_prefix_matches_separate_loudness_calls_bit_for_bit() {
        let k = frames(&[(15.0, ms(-20.0)), (10.0, ms(-38.0)), (5.0, 0.0)]);
        let (st, mo) = short_term_and_momentary(&k);
        assert_eq!(st, short_term(&k));
        assert_eq!(mo, momentary(&k));
        assert_eq!(
            song_loudness_from_curves(&k, &st, &mo, 20.0),
            song_loudness(&k, 20.0)
        );
        let (empty_st, empty_mo) = short_term_and_momentary(&[]);
        assert!(empty_st.is_empty());
        assert!(empty_mo.is_empty());
    }
}
