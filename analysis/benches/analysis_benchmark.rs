use std::{f64::consts::PI, hint::black_box, time::Duration};

use analysis::analysis::{StreamingAnalyzer, analyze_audio};
use criterion::{Criterion, criterion_group, criterion_main};
use fsio::FsIo;

fn synth_audio(sample_rate: u32, seconds: f64) -> Vec<f32> {
    let n = (sample_rate as f64 * seconds) as usize;
    (0..n)
        .map(|i| {
            let t = i as f64 / sample_rate as f64;
            (0.45 * (2.0 * PI * 220.0 * t).sin()
                + 0.25 * (2.0 * PI * 880.0 * t).sin()
                + 0.15 * (2.0 * PI * 2200.0 * t).cos()) as f32
        })
        .collect()
}

fn cpu_analysis_benchmark(c: &mut Criterion) {
    let fsio = FsIo::new();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/startup_0.ogg");
    let mut group = c.benchmark_group("cpu analysis");
    group
        .significance_level(0.01)
        .sample_size(10)
        .measurement_time(Duration::from_secs(30));
    group.bench_function("current analysis", |b| {
        b.iter(|| {
            analyze_audio(&fsio, black_box(path), 1024, 512, None)
                .unwrap()
                .unwrap()
        })
    });
    for sample_rate in [44_100u32, 48_000, 96_000] {
        let pcm = synth_audio(sample_rate, 15.0);
        group.bench_function(format!("streaming_{sample_rate}hz_15s"), |b| {
            b.iter(|| {
                let mut analyzer = StreamingAnalyzer::new(1024, 512, None).unwrap();
                for chunk in black_box(&pcm).chunks(4096) {
                    analyzer.push_mono_samples(sample_rate, chunk);
                }
                analyzer.finish().unwrap().unwrap()
            })
        });
    }
    group.finish();
}

criterion_group!(benches, cpu_analysis_benchmark);
criterion_main!(benches);
