use crate::analyzer::core_analyzer::Analyzer;
use crate::analyzer::sub_analyzer::SubAnalyzer;
use crate::utils::hanning_window::build_hanning_window;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use realfft::{RealFftPlanner, RealToComplex};
use rustfft::num_complex::Complex;

use media_compute::audio::{AudioKernels, time_domain_stats};

type CachedCpuFftResources = (Arc<dyn RealToComplex<f32>>, Arc<[f32]>);

fn cached_cpu_fft_resources(window_size: usize) -> CachedCpuFftResources {
    static CACHE: OnceLock<RwLock<HashMap<usize, CachedCpuFftResources>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some((fft, win)) = cache
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&window_size)
    {
        return (Arc::clone(fft), Arc::clone(win));
    }
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(window_size);
    let win: Arc<[f32]> = build_hanning_window(window_size).into();
    let mut guard = cache
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = guard.entry(window_size).or_insert((fft, win));
    (Arc::clone(&entry.0), Arc::clone(&entry.1))
}

pub struct CpuSubAnalyzer {
    cpu_fft: Arc<dyn RealToComplex<f32>>,
    fft_output_buffer: Vec<Complex<f32>>,
    fft_input_buffer: Vec<f32>,
    fft_scratch_buffer: Vec<Complex<f32>>,
    hanning_window: Arc<[f32]>,
    kernels: AudioKernels,
}

impl CpuSubAnalyzer {
    pub fn new(window_size: usize) -> Self {
        let (cpu_fft, hanning_window) = cached_cpu_fft_resources(window_size);

        let fft_output_buffer = cpu_fft.make_output_vec();
        let fft_input_buffer = cpu_fft.make_input_vec();
        let fft_scratch_buffer = cpu_fft.make_scratch_vec();

        CpuSubAnalyzer {
            cpu_fft,
            fft_output_buffer,
            fft_input_buffer,
            fft_scratch_buffer,
            hanning_window,
            kernels: AudioKernels::new(),
        }
    }
}

impl SubAnalyzer for CpuSubAnalyzer {
    fn process_audio_chunk(&mut self, core: &mut Analyzer, chunk: &[f32], _force: bool) {
        let (rms, zcr, energy) = time_domain_stats(chunk);
        core.total_rms += rms as f64;
        core.total_zcr += zcr;
        core.total_energy += energy as f64;
        self.kernels
            .apply_window(chunk, &self.hanning_window, &mut self.fft_input_buffer);
        self.cpu_fft
            .process_with_scratch(
                &mut self.fft_input_buffer,
                &mut self.fft_output_buffer,
                &mut self.fft_scratch_buffer,
            )
            .expect("Real FFT processing failed");
        core.count += 1;
        for (sum, bin) in core.avg_spectrum.iter_mut().zip(&self.fft_output_buffer) {
            *sum += bin.norm_sqr();
        }
    }
}
