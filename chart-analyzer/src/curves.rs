//! The beat-free curves of the chart : the harmonic
//! change and the note density. They do not depend on a beat, so they work for music without one.
//! (The swell and the loudness range are in `loudness`, the per-frame drum weight in `drum`.)
//! All are on the coarse grid of `curves.hop`, and every value is finite.

use std::f64::consts::PI;

use crate::drum::merge_events;
use crate::front::CFPS;

/// The radii of the three circles of the tonal centroid (fifths, minor thirds, major thirds):
/// Harte, Sandler and Gasser 2006, section 3.1.
pub const TONAL_RADII: [f64; 3] = [1.0, 1.0, 0.5];
/// The angles per pitch class of the same three circles: 7π/6, 3π/2 and 2π/3 (equation 3).
pub const TONAL_ANGLES: [f64; 3] = [7.0 * PI / 6.0, 3.0 * PI / 2.0, 2.0 * PI / 3.0];
/// The σ of the Gaussian that smooths the tonal centroid, in the paper's frames (section 3.2).
pub const HCDF_SIGMA_FRAMES: f64 = 8.0;
/// The paper's frame length (s): a 743 ms constant-Q window overlapped by 7/8, "an effective
/// frame length of 93 ms" (section 3). It converts the σ to seconds.
pub const HCDF_FRAME_S: f64 = 0.093;
/// The window (s) the note density counts events over: the short-term window of EBU Tech 3341,
/// so that all three curves share one time scale.
pub const NOTE_WINDOW_S: f64 = 3.0;
/// Events of the harmonic and mid streams closer than this (s) are one (the evaluation's merge).
pub const NOTE_MERGE_S: f64 = 0.03;

/// The harmonic change detection function (Harte et al. 2006) of the coarse chroma frames: see
/// [`crate::operators::tonal_centroid_hcdf`], which holds the arithmetic; `k_power` is the K-weighted
/// mean square of each frame (a frame under the -70 LUFS gate has no centroid).
pub fn harmonic_change(chroma: &[[f64; 12]], k_power: &[f64]) -> Vec<f64> {
    crate::operators::tonal_centroid_hcdf(chroma, k_power)
}

/// The note density (events per second) at each of `n` coarse frames: the `harmonic` and `mid`
/// events (`[t, strength]`, sorted), merged within [`NOTE_MERGE_S`], counted over the window of
/// [`NOTE_WINDOW_S`] centred on the frame and divided by the part of the window inside the song
/// (`duration` s). On a song with drums the mid events are drum hits too, so it counts note and
/// mid-percussive activity.
pub fn note_density(harmonic: &[[f64; 2]], mid: &[[f64; 2]], n: usize, duration: f64) -> Vec<f64> {
    let mut all: Vec<[f64; 2]> = harmonic.iter().chain(mid).copied().collect();
    all.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let times: Vec<f64> = merge_events(&all, NOTE_MERGE_S)
        .iter()
        .map(|e| e[0])
        .collect();
    let half = NOTE_WINDOW_S / 2.0;
    (0..n)
        .map(|i| {
            let t = i as f64 / CFPS;
            let (lo, hi) = ((t - half).max(0.0), (t + half).min(duration));
            if hi <= lo {
                return 0.0;
            }
            let count = times.partition_point(|&e| e <= hi) - times.partition_point(|&e| e < lo);
            count as f64 / (hi - lo)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operators::tonal_centroid;

    fn pitch(classes: &[usize]) -> [f64; 12] {
        let mut c = [0.0; 12];
        classes.iter().for_each(|&k| c[k] = 1.0);
        c
    }

    #[test]
    fn the_centroid_of_a_fifth_is_nearer_than_that_of_a_tritone() {
        // C and G are a fifth apart, C and F# a tritone: the fifth's two centroids are closer.
        let d = |a: usize, b: usize| {
            let (x, y) = (tonal_centroid(&pitch(&[a])), tonal_centroid(&pitch(&[b])));
            x.iter()
                .zip(&y)
                .map(|(p, q)| (p - q).powi(2))
                .sum::<f64>()
                .sqrt()
        };
        assert!(d(0, 7) < d(0, 4) && d(0, 4) < d(0, 3) && d(0, 3) < d(0, 6));
    }

    #[test]
    fn an_empty_chroma_has_a_zero_centroid() {
        assert_eq!(tonal_centroid(&[0.0; 12]), [0.0; 6]);
        assert!(
            harmonic_change(&[[0.0; 12]; 50], &[1.0; 50])
                .iter()
                .all(|&v| v == 0.0)
        );
        assert!(harmonic_change(&[], &[]).is_empty());
        assert_eq!(harmonic_change(&[pitch(&[0])], &[1.0]), vec![0.0]);
    }

    #[test]
    fn a_chord_change_peaks_at_the_change() {
        let mut chroma = vec![pitch(&[0, 4, 7]); 200];
        chroma.extend(vec![pitch(&[5, 9, 0]); 200]);
        let xi = harmonic_change(&chroma, &[1.0; 400]);
        let top = (0..xi.len())
            .max_by(|&a, &b| xi[a].total_cmp(&xi[b]))
            .unwrap();
        assert!((top as i64 - 200).abs() <= 1, "peak at {top}");
        assert!(xi[50] < 1e-6 && xi[350] < 1e-6);
    }

    #[test]
    fn the_density_counts_the_window_inside_the_song() {
        // 2 events a second for 10 s: the density reads 2 everywhere, the ends too.
        let events: Vec<[f64; 2]> = (0..20).map(|k| [0.25 + 0.5 * k as f64, 1.0]).collect();
        let d = note_density(&events, &[], 200, 10.0);
        for (i, v) in d.iter().enumerate() {
            assert!((v - 2.0).abs() <= 0.7, "frame {i}: {v}");
        }
        let mean = d.iter().sum::<f64>() / d.len() as f64;
        assert!((mean - 2.0).abs() < 0.05, "{mean}");
        // The same events in both streams, 20 ms apart, are counted once.
        let twin: Vec<[f64; 2]> = events.iter().map(|e| [e[0] + 0.02, 1.0]).collect();
        let twinned = note_density(&events, &twin, 200, 10.0);
        let mean_twin = twinned.iter().sum::<f64>() / twinned.len() as f64;
        assert!((mean_twin - mean).abs() < 0.02, "{mean_twin}");
        assert!(note_density(&[], &[], 10, 5.0).iter().all(|&v| v == 0.0));
    }

    /// `HCDF silence guard`. Domain: a chroma frame
    /// of sound has an L1 norm far above 1e-9; digital silence has 0. `EPS32` (1e-9) lies strictly between.
    /// Both ends through `tonal_centroid` and through the consumer `harmonic_change`: a norm under
    /// `EPS32` gives the same curve as exact silence (no division by a vanishing norm), and a norm
    /// of `EPS32` itself is not guarded.
    #[test]
    fn hcdf_silence_guard_bounds() {
        let eps = f64::from(crate::front::EPS32);
        let frame = |norm: f64| {
            let mut c = [0.0; 12];
            c[0] = norm;
            c
        };
        assert_eq!(tonal_centroid(&frame(0.0)), [0.0; 6]);
        assert_eq!(tonal_centroid(&frame(eps * 0.5)), [0.0; 6]);
        assert_ne!(tonal_centroid(&frame(eps)), [0.0; 6]);

        let curve = |silent: [f64; 12]| {
            let mut chroma = vec![pitch(&[0, 4, 7]); 40];
            chroma.extend(vec![silent; 40]);
            chroma.extend(vec![pitch(&[2, 5, 9]); 40]);
            harmonic_change(&chroma, &[1.0; 120])
        };
        let empty = curve([0.0; 12]);
        assert!(empty.iter().all(|v| v.is_finite()));
        assert_eq!(curve(frame(eps * 0.5)), empty, "EPS32 / 2");
        assert_ne!(curve(frame(eps)), empty, "EPS32");
    }

    /// `HCDF silence guard`, the gate in front of it (`C (structural)`): a frame under the
    /// absolute gate of BS.1770-5 (-70 LUFS, a K-weighted mean square under
    /// `loudness::silent_power`) has a zero centroid whatever its chroma holds, and a frame at the
    /// gate keeps its own. So the guard of `EPS32` only keeps a division by zero away: with the
    /// gate on, a chroma norm of a tenth of `EPS32` and one of ten times it make the same curve.
    #[test]
    fn the_absolute_gate_decides_silence_before_the_epsilon_guard() {
        let gate = crate::loudness::silent_power();
        assert!((gate / 1.17246530458e-7 - 1.0).abs() < 1e-9, "{gate}");
        let chord = |p: f64| {
            let mut chroma = vec![pitch(&[0, 4, 7]); 40];
            chroma.extend(vec![pitch(&[2, 5, 9]); 40]);
            (chroma, vec![p; 80])
        };
        let (chroma, under) = chord(gate * 0.5);
        assert!(harmonic_change(&chroma, &under).iter().all(|&v| v == 0.0));
        let (chroma, at) = chord(gate);
        assert!(harmonic_change(&chroma, &at).iter().any(|&v| v > 0.0));
        // A chroma of sound has a norm of 1 here, and the guard moves a decade either way
        // without a change; a frame of norm under all three (a twentieth of `EPS32`) is zeroed
        // by all three.
        let eps = f64::from(crate::front::EPS32);
        let curve = |mult: f64| {
            let mut chroma = vec![pitch(&[0, 4, 7]); 40];
            chroma.extend(vec![[eps * 0.05 / 12.0; 12]; 20]);
            chroma.extend(vec![pitch(&[2, 5, 9]); 40]);
            crate::operators::tonal_centroid_hcdf_with(&chroma, &[1.0; 100], eps * mult)
        };
        assert_eq!(curve(0.1), curve(1.0));
        assert_eq!(curve(10.0), curve(1.0));
        // The norm guard of the centroid itself is that of the gate-free reading.
        assert_eq!(
            crate::operators::tonal_centroid_with(&[eps * 0.05 / 12.0; 12], eps),
            [0.0; 6]
        );
    }
}
