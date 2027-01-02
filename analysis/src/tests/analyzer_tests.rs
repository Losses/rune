#[cfg(test)]
mod tests {
    use fsio::FsIo;
    use log::info;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::analyzer::core_analyzer::Analyzer;
    use crate::utils::features::{
        create_chroma_filter_bank, create_mel_filter_bank, create_sparse_mel_filter_bank, dct,
        loudness, mel_bands, mel_bands_sparse, normalize_by_column, spectral_flux,
        spectral_flux_from_zero, spectral_rolloff,
    };
    use crate::utils::hanning_window::build_hanning_window;

    struct TempDirGuard(PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_temp_audio(ext: &str, ffmpeg_args: &[&str]) -> Option<(TempDirGuard, PathBuf)> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rune_analysis_test_{}_{}_{}",
            std::process::id(),
            ext,
            id
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        let guard = TempDirGuard(dir.clone());
        let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/startup_0.ogg");
        let out = dir.join(format!("fixture.{ext}"));
        let status = match Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-i", src])
            .args(ffmpeg_args)
            .arg(&out)
            .status()
        {
            Ok(status) => status,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipping {ext} codec test: ffmpeg not found");
                return None;
            }
            Err(err) => panic!("failed to spawn ffmpeg for {ext}: {err}"),
        };
        assert!(status.success(), "ffmpeg failed for {ext}: {status}");
        Some((guard, out))
    }

    #[test]
    fn test_analyze_cpu_v2_is_deterministic() {
        let fsio = FsIo::new();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/startup_0.ogg");
        let run = || {
            Analyzer::new(1024, 512, None)
                .process(&fsio, path)
                .unwrap()
                .unwrap()
        };
        let a = run();
        let b = run();
        assert_eq!(a.spectrum, b.spectrum);
        assert_eq!(a.rms, b.rms);
        assert_eq!(a.energy, b.energy);
        assert_eq!(a.zcr, b.zcr);
        assert!(a.total_samples > 0 && a.rms.is_finite());
        assert_eq!(a.spectrum.len(), 513);
        assert!(a.spectrum.iter().any(|&x| x > 0.0));
    }

    #[test]
    fn test_analyze_opus() {
        let _ = tracing_subscriber::fmt().with_test_writer().try_init();
        let Some((_guard, path)) = make_temp_audio("opus", &["-c:a", "libopus", "-ar", "48000"])
        else {
            return;
        };
        let file_path = path.to_str().expect("utf8 temp path");
        let fsio = FsIo::new();
        let mut analyzer = Analyzer::new(1024, 512, None);
        let desc = analyzer
            .process(&fsio, file_path)
            .expect("Opus decode should not error")
            .expect("Opus analysis should return Some");
        assert!(desc.total_samples > 0);
        assert_eq!(desc.sample_rate, 48000);
        assert!(desc.duration > 0.0);
        assert!(desc.rms.is_finite() && desc.rms > 0.0);
        assert!(desc.energy.is_finite() && desc.energy > 0.0);
        assert!(desc.spectrum.iter().any(|&x| x > 0.0));
        info!(
            "Opus analysis result: sample_rate={}, duration={}, total_samples={}",
            desc.sample_rate, desc.duration, desc.total_samples
        );
    }

    #[test]
    fn test_analyze_aac() {
        let _ = tracing_subscriber::fmt().with_test_writer().try_init();
        let Some((_guard, path)) = make_temp_audio("m4a", &["-c:a", "aac", "-ar", "44100"]) else {
            return;
        };
        let file_path = path.to_str().expect("utf8 temp path");
        let fsio = FsIo::new();
        let mut analyzer = Analyzer::new(1024, 512, None);
        let desc = analyzer
            .process(&fsio, file_path)
            .expect("AAC decode should not error")
            .expect("AAC analysis should return Some");
        assert!(desc.total_samples > 0);
        assert_eq!(desc.sample_rate, 44100);
        assert!(desc.duration > 0.0);
        assert!(desc.rms.is_finite() && desc.rms > 0.0);
        assert!(desc.energy.is_finite() && desc.energy > 0.0);
        assert!(desc.spectrum.iter().any(|&x| x > 0.0));
        info!(
            "AAC analysis result: sample_rate={}, duration={}, total_samples={}",
            desc.sample_rate, desc.duration, desc.total_samples
        );
    }

    #[test]
    fn sparse_mel_filterbank_matches_dense_bit_for_bit() {
        let sr = 11025.0;
        let window_size = 1024;
        let dense = create_mel_filter_bank(13, sr, window_size);
        let sparse = create_sparse_mel_filter_bank(13, sr, window_size);
        let amp: Vec<f32> = (0..window_size / 2)
            .map(|i| ((i as f32 * 0.13).sin().abs() + 0.01) * 0.5)
            .collect();
        let expected = mel_bands(&amp, &dense, window_size).unwrap();
        let actual = mel_bands_sparse(&amp, &sparse, window_size).unwrap();
        assert_eq!(expected.len(), actual.len());
        for (a, b) in actual.iter().zip(&expected) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }

    #[test]
    fn feature_safety_guards_handle_empty_and_zero_inputs() {
        assert!(build_hanning_window(0).is_empty());
        assert_eq!(build_hanning_window(1), vec![1.0]);
        assert!(normalize_by_column(Vec::new()).is_empty());
        assert_eq!(
            normalize_by_column(vec![vec![0.0, 2.0], vec![0.0, 2.0]]),
            vec![vec![0.0, 0.5], vec![0.0, 0.5]]
        );
        assert!(create_chroma_filter_bank(0, 11025.0, 1024, 5.0, 2.0, true, 440.0).is_empty());
        assert!(create_chroma_filter_bank(12, 11025.0, 1, 5.0, 2.0, true, 440.0).is_empty());
        let empty_loud = loudness(&[], &[], Some(24)).unwrap();
        assert_eq!(empty_loud.specific.len(), 24);
        assert_eq!(empty_loud.total, 0.0);
        let zero_bands = loudness(&[1.0], &[1.0], Some(0)).unwrap();
        assert!(zero_bands.specific.is_empty());
        assert_eq!(zero_bands.total, 0.0);
        assert_eq!(spectral_rolloff(&[], 11025.0), 0.0);
        assert_eq!(spectral_flux(&[1.0, 2.0], &[1.0, 1.0], 2), 0.0);
        assert_eq!(spectral_flux_from_zero(&[3.0, 4.0], 4), 7.0);
        assert_eq!(dct(&[1.0; 4], None).len(), 4);
    }
}
