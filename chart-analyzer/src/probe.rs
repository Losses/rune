//! Test-only counters of a guard: how often its comparison ran
//! (`executions`) and how often it took the guard branch (`triggers`). The probes are
//! `#[cfg(test)]` lines before the comparison, so the production build does not have them.

use std::collections::BTreeMap;
use std::sync::Mutex;

static COUNTS: Mutex<BTreeMap<&'static str, (u64, u64)>> = Mutex::new(BTreeMap::new());

/// The comparison of guard `name` ran, and `tripped` says whether it took the guard branch.
pub(crate) fn seen(name: &'static str, tripped: bool) {
    let mut counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = counts.entry(name).or_default();
    entry.0 += 1;
    entry.1 += u64::from(tripped);
}

static PEAKS: Mutex<BTreeMap<&'static str, f64>> = Mutex::new(BTreeMap::new());

/// The largest value of `name` seen so far.
pub(crate) fn peak(name: &'static str, value: f64) {
    let mut peaks = PEAKS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = peaks.entry(name).or_insert(value);
    *entry = entry.max(value);
}

/// The peaks so far, and starts again.
pub(crate) fn take_peaks() -> BTreeMap<&'static str, f64> {
    std::mem::take(&mut *PEAKS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The counts so far, and starts again from 0.
pub(crate) fn take() -> BTreeMap<&'static str, (u64, u64)> {
    std::mem::take(&mut *COUNTS.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use fsio::FsIo;

    type Track = (Vec<[f64; 12]>, Vec<f64>, Vec<f64>);

    use super::*;

    /// The dev replay of the analyzer guards: every dev track through
    /// the real `decode` and `curves::harmonic_change`, with the counts the probes gave. It is
    /// run by hand and reads the dev tracks from the `audio` fields of the chart files of
    /// `GUARD_CHARTS_DIR` (chart files the analyzer wrote), writing `GUARD_OUT`:
    ///
    /// `GUARD_CHARTS_DIR=... GUARD_OUT=... cargo test --release -p chart_analyzer --lib
    /// dev_guard_counts -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the dev tracks; run by hand"]
    fn dev_guard_counts() {
        let dir = std::env::var("GUARD_CHARTS_DIR").expect("GUARD_CHARTS_DIR");
        let out = std::env::var("GUARD_OUT").expect("GUARD_OUT");
        let mut audio: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| {
                let text = std::fs::read_to_string(e.ok()?.path()).ok()?;
                let value: serde_json::Value = serde_json::from_str(&text).ok()?;
                Some(PathBuf::from(value["audio"].as_str()?))
            })
            .collect();
        audio.sort();
        let next = AtomicUsize::new(0);
        let failed = AtomicUsize::new(0);
        let peak = Mutex::new(0.0f64);
        let tracks: Mutex<Vec<Track>> = Mutex::new(vec![]);
        let fsio = FsIo::new();
        // Pass 1: every track through the real `decode` and `curves::harmonic_change`.
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(path) = audio.get(i) else { break };
                        let Ok(pcm) = crate::decode::decode(&fsio, Path::new(path)) else {
                            failed.fetch_add(1, Ordering::Relaxed);
                            continue;
                        };
                        {
                            let top = pcm.iter().fold(0.0f64, |m, v| m.max(f64::from(v.abs())));
                            let mut p = peak.lock().unwrap();
                            *p = p.max(top);
                        }
                        let f = crate::front::front(&pcm);
                        let curve = crate::curves::harmonic_change(&f.chroma, &f.k_power);
                        tracks.lock().unwrap().push((f.chroma, f.k_power, curve));
                    }
                });
            }
        });
        let counts = take();
        let peaks = take_peaks();
        // Pass 2, on the stored chroma and K-weighted power: the norms around EPS32, and what ten
        // times and a tenth of it do to the rounded curve (the curve of a chart has three
        // decimals). With the -70 LUFS gate in front of the guard the three curves of every track
        // are the same.
        let eps = f64::from(crate::front::EPS32);
        let norm = |c: &[f64; 12]| c.iter().map(|v| v.abs()).sum::<f64>();
        let rounded =
            |c: &[f64]| -> Vec<i64> { c.iter().map(|v| (v * 1000.0).round() as i64).collect() };
        let tracks = tracks.into_inner().unwrap();
        let (mut below_max, mut above_min, mut min_nonzero) =
            (0.0f64, f64::INFINITY, f64::INFINITY);
        let (mut band, mut changed) = ([0usize; 2], [0usize; 2]);
        let silent = crate::loudness::silent_power();
        for (chroma, k_power, curve) in &tracks {
            for (c, &p) in chroma.iter().zip(k_power) {
                // The frames the gate keeps: the ones the guard of `EPS32` can still decide.
                if p < silent {
                    continue;
                }
                let n = norm(c);
                if n > 0.0 {
                    min_nonzero = min_nonzero.min(n);
                }
                if n < eps {
                    below_max = below_max.max(n);
                } else {
                    above_min = above_min.min(n);
                }
            }
            for (k, mult) in [0.1, 10.0].into_iter().enumerate() {
                let (low, high) = (eps.min(eps * mult), eps.max(eps * mult));
                band[k] += chroma
                    .iter()
                    .zip(k_power)
                    .filter(|&(c, &p)| p >= silent && (low..high).contains(&norm(c)))
                    .count();
                let moved = crate::operators::tonal_centroid_hcdf_with(chroma, k_power, eps * mult);
                if rounded(&moved) != rounded(curve) {
                    changed[k] += 1;
                }
            }
        }
        let doc = serde_json::json!({
            "tracks": audio.len(),
            "decode_failed": failed.load(Ordering::Relaxed),
            "coarse_frames": tracks.iter().map(|(c, _, _)| c.len()).sum::<usize>(),
            "largest_abs_sample_of_the_decoded_pcm": *peak.lock().unwrap(),
            "peaks": peaks.iter().map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect::<serde_json::Map<_, _>>(),
            "smallest_nonzero_chroma_norm": min_nonzero,
            "largest_norm_below_eps32": below_max,
            "smallest_norm_from_eps32": above_min,
            "frames_in_eps32_over_10_to_eps32": band[0],
            "frames_in_eps32_to_10_eps32": band[1],
            "tracks_whose_rounded_curve_changes_at_eps32_over_10": changed[0],
            "tracks_whose_rounded_curve_changes_at_10_eps32": changed[1],
            "counts": counts.iter().map(|(k, (e, t))| (k.to_string(), serde_json::json!({"executions": e, "triggers": t}))).collect::<serde_json::Map<_, _>>(),
        });
        std::fs::write(&out, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        println!("{doc}");
    }
}
