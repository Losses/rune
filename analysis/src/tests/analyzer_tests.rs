#[cfg(test)]
mod tests {
    use fsio::FsIo;
    use log::info;
    use std::path::Path;

    use crate::analyzer::core_analyzer::Analyzer;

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
        assert!(a.spectrum.iter().any(|x| x.re > 0.0));
    }

    #[test]
    fn test_analyze_opus() {
        let _ = tracing_subscriber::fmt().with_test_writer().try_init();
        let file_path = "/tmp/test_startup.opus";
        if !Path::new(file_path).exists() {
            return;
        }
        let fsio = FsIo::new();
        let mut analyzer = Analyzer::new(1024, 512, None);
        let result = analyzer.process(&fsio, file_path).unwrap();
        assert!(result.is_some(), "Opus analysis should succeed");
        let desc = result.unwrap();
        assert!(desc.total_samples > 0);
        assert_eq!(desc.sample_rate, 48000);
        info!(
            "Opus analysis result: sample_rate={}, duration={}, total_samples={}",
            desc.sample_rate, desc.duration, desc.total_samples
        );
    }

    #[test]
    fn test_analyze_aac() {
        let _ = tracing_subscriber::fmt().with_test_writer().try_init();
        let file_path = "/tmp/test_startup.m4a";
        if !Path::new(file_path).exists() {
            return;
        }
        let fsio = FsIo::new();
        let mut analyzer = Analyzer::new(1024, 512, None);
        let result = analyzer.process(&fsio, file_path).unwrap();
        assert!(result.is_some(), "AAC analysis should succeed");
        let desc = result.unwrap();
        assert!(desc.total_samples > 0);
        assert_eq!(desc.sample_rate, 44100);
        info!(
            "AAC analysis result: sample_rate={}, duration={}, total_samples={}",
            desc.sample_rate, desc.duration, desc.total_samples
        );
    }
}
