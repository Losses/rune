import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../bindings/bindings.dart';
import 'api/gpu_benchmark.dart';
import 'platform.dart';

/// Resolved GPU benchmark metrics for the current device's renderer GPU.
@immutable
class GpuPerformanceInfo {
  const GpuPerformanceInfo({
    required this.rendererName,
    this.matchedKey,
    required this.status,
    this.score,
    this.onscreenFps,
    this.tier,
    this.confidencePct,
    required this.isImputed,
  });

  final String rendererName;
  final String? matchedKey;
  final GpuMatchStatus status;
  final int? score;
  final int? onscreenFps;
  final int? tier;
  final int? confidencePct;
  final bool isImputed;
}

/// Queries the native platform for the GPU currently used to render Rune and
/// lazily resolves + caches its performance tier and score from the embedded
/// `gpu_catalog` database.
class GpuInfo {
  static const String channelName = 'ci.not.rune/gpu_info';
  static const MethodChannel _defaultChannel = MethodChannel(channelName);

  static GpuPerformanceInfo? _cachedPerformance;
  static Future<GpuPerformanceInfo?>? _inFlightPerformance;

  /// Returns the cached GPU performance metadata if [getPerformance] has
  /// already resolved it, or `null` otherwise.
  static GpuPerformanceInfo? get cachedPerformance => _cachedPerformance;

  /// Convenience accessor for the cached `detect-gpu`-aligned tier (`0..=3`).
  static int? get cachedTier => _cachedPerformance?.tier;

  /// Convenience accessor for the cached benchmark score (uncapped 1080p FPS).
  static int? get cachedScore => _cachedPerformance?.score;

  /// Clears the cached GPU performance result. Intended for tests only.
  @visibleForTesting
  static void resetCacheForTesting() {
    _cachedPerformance = null;
    _inFlightPerformance = null;
  }

  /// Lazily queries the renderer GPU and resolves its benchmark score and tier
  /// once, caching the result in memory for subsequent calls.
  static Future<GpuPerformanceInfo?> getPerformance({
    bool forceRefresh = false,
    Future<String?> Function()? rendererProvider,
    Future<LookupGpuBenchmarkResponse> Function(
      String rendererName, {
      bool? isMobileHint,
    })? benchmarkLookup,
    bool? isMobileHint,
  }) {
    if (!forceRefresh) {
      final cached = _cachedPerformance;
      if (cached != null) {
        return Future.value(cached);
      }
      final inFlight = _inFlightPerformance;
      if (inFlight != null) {
        return inFlight;
      }
    }

    final resolveRenderer = rendererProvider ?? () => getRendererGpu();
    final resolveBenchmark = benchmarkLookup ?? lookupGpuBenchmark;
    final mobileHint = isMobileHint ?? isMobile;

    late final Future<GpuPerformanceInfo?> future;
    future = () async {
      final rendererName = (await resolveRenderer())?.trim();
      if (rendererName == null || rendererName.isEmpty) {
        return null;
      }
      try {
        final response = await resolveBenchmark(
          rendererName,
          isMobileHint: mobileHint,
        );
        final info = GpuPerformanceInfo(
          rendererName: rendererName,
          matchedKey: response.matchedKey,
          status: response.status,
          score: response.score,
          onscreenFps: response.onscreenFps,
          tier: response.tier,
          confidencePct: response.confidencePct,
          isImputed: response.isImputed,
        );
        _cachedPerformance = info;
        return info;
      } catch (_) {
        return GpuPerformanceInfo(
          rendererName: rendererName,
          status: GpuMatchStatus.notFound,
          isImputed: false,
        );
      } finally {
        if (identical(_inFlightPerformance, future)) {
          _inFlightPerformance = null;
        }
      }
    }();

    _inFlightPerformance = future;
    return future;
  }

  /// Returns the renderer GPU name reported by the host platform, or `null`
  /// when unavailable or unsupported.
  static Future<String?> getRendererGpu({MethodChannel? channel}) async {
    try {
      final result =
          await (channel ?? _defaultChannel).invokeMethod<String>(
        'getRendererGpu',
      );
      final trimmed = result?.trim();
      if (trimmed == null || trimmed.isEmpty) {
        return null;
      }
      return trimmed;
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }
}
