use gpu_catalog::{GpuCatalog, LookupMatchKind};
use rinf::{DartSignal, RustSignal};

use crate::messages::{GpuMatchStatus, LookupGpuBenchmarkRequest, LookupGpuBenchmarkResponse};

/// Resolves a local GPU renderer string against the lazily initialized embedded catalog.
pub fn lookup_gpu_benchmark(request: &LookupGpuBenchmarkRequest) -> LookupGpuBenchmarkResponse {
    let result = GpuCatalog::embedded().lookup(&request.renderer_name, request.is_mobile_hint);
    let status = match result.status {
        LookupMatchKind::Exact => GpuMatchStatus::Exact,
        LookupMatchKind::FuzzyVersion => GpuMatchStatus::FuzzyVersion,
        LookupMatchKind::Substring => GpuMatchStatus::Substring,
        LookupMatchKind::GenericAppleSilicon => GpuMatchStatus::GenericAppleSilicon,
        LookupMatchKind::Blocklisted => GpuMatchStatus::Blocklisted,
        LookupMatchKind::NotFound => GpuMatchStatus::NotFound,
    };

    LookupGpuBenchmarkResponse {
        status,
        matched_key: result.matched_key,
        score: result.fps_545.or(result.fps).map(u32::from),
        onscreen_fps: result.fps.map(u32::from),
        tier: result.tier,
        confidence_pct: result.confidence_pct,
        is_imputed: result.is_imputed,
        call_id: request.call_id,
    }
}

/// Receives device-local GPU benchmark lookup requests from Dart and replies immediately.
pub async fn receive_gpu_benchmark_requests() {
    let receiver = LookupGpuBenchmarkRequest::get_dart_signal_receiver();

    while let Some(pack) = receiver.recv().await {
        lookup_gpu_benchmark(&pack.message).send_signal_to_dart();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_desktop_rtx_and_angle_strings() {
        let exact = lookup_gpu_benchmark(&LookupGpuBenchmarkRequest {
            renderer_name: "NVIDIA GeForce RTX 4090".to_owned(),
            is_mobile_hint: Some(false),
            call_id: Some(7),
        });
        assert_eq!(exact.status, GpuMatchStatus::Exact);
        assert_eq!(exact.tier, Some(3));
        assert!(exact.score.is_some_and(|s| s > 1000));
        assert_eq!(exact.call_id, Some(7));

        let angle = lookup_gpu_benchmark(&LookupGpuBenchmarkRequest {
            renderer_name: "ANGLE (NVIDIA, NVIDIA GeForce RTX 4090 Direct3D11 vs_5_0 ps_5_0)"
                .to_owned(),
            is_mobile_hint: Some(false),
            call_id: Some(8),
        });
        assert_eq!(angle.status, GpuMatchStatus::Exact);
        assert_eq!(angle.tier, Some(3));
        assert!(angle.score.is_some_and(|s| s > 1000));
    }

    #[test]
    fn resolves_blocklisted_apple_gpu_and_unknown() {
        let swift = lookup_gpu_benchmark(&LookupGpuBenchmarkRequest {
            renderer_name: "Google SwiftShader Device (LLVM 10.0.0)".to_owned(),
            is_mobile_hint: Some(false),
            call_id: None,
        });
        assert_eq!(swift.status, GpuMatchStatus::Blocklisted);
        assert_eq!(swift.tier, Some(0));
        assert_eq!(swift.score, Some(0));

        let apple = lookup_gpu_benchmark(&LookupGpuBenchmarkRequest {
            renderer_name: "Apple GPU".to_owned(),
            is_mobile_hint: Some(false),
            call_id: None,
        });
        assert_eq!(apple.status, GpuMatchStatus::GenericAppleSilicon);
        assert_eq!(apple.tier, Some(3));
        assert_eq!(apple.score, Some(60));

        let unknown = lookup_gpu_benchmark(&LookupGpuBenchmarkRequest {
            renderer_name: "Totally Imaginary Accelerator 99999X".to_owned(),
            is_mobile_hint: Some(false),
            call_id: None,
        });
        assert_eq!(unknown.status, GpuMatchStatus::NotFound);
        assert_eq!(unknown.tier, None);
        assert_eq!(unknown.score, None);
    }
}
