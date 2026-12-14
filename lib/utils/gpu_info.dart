import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../bindings/bindings.dart';
import 'api/gpu_benchmark.dart';
import 'platform.dart';

/// Raw renderer GPU identity reported by the host platform (name plus optional
/// PCI vendor, device, and revision identifiers on Windows/Linux).
@immutable
class RendererGpuInfo {
  const RendererGpuInfo({
    required this.name,
    this.vendorId,
    this.deviceId,
    this.revision,
  });

  final String name;
  final int? vendorId;
  final int? deviceId;
  final int? revision;
}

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
    this.quirks = 0,
    this.vendorId,
    this.deviceId,
    this.revision,
  });

  final String rendererName;
  final String? matchedKey;
  final GpuMatchStatus status;
  final int? score;
  final int? onscreenFps;
  final int? tier;
  final int? confidencePct;
  final bool isImputed;
  final int quirks;
  final int? vendorId;
  final int? deviceId;
  final int? revision;
}

/// Queries the native platform for the GPU currently used to render Rune and
/// lazily resolves + caches its performance tier, score, and driver quirks
/// from the embedded `gpu_catalog` database.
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

  /// Convenience accessor for the cached driver quirks bitmask.
  static int get cachedQuirks => _cachedPerformance?.quirks ?? 0;

  /// Clears the cached GPU performance result. Intended for tests only.
  @visibleForTesting
  static void resetCacheForTesting() {
    _cachedPerformance = null;
    _inFlightPerformance = null;
  }

  /// Lazily queries the renderer GPU (including PCI IDs on Windows/Linux) and
  /// resolves its benchmark score, tier, and quirks once, caching the result
  /// in memory for subsequent calls.
  static Future<GpuPerformanceInfo?> getPerformance({
    bool forceRefresh = false,
    Future<String?> Function()? rendererProvider,
    Future<RendererGpuInfo?> Function()? rendererInfoProvider,
    Future<LookupGpuBenchmarkResponse> Function(
      String rendererName, {
      bool? isMobileHint,
    })? benchmarkLookup,
    Future<LookupGpuBenchmarkResponse> Function(
      String rendererName, {
      bool? isMobileHint,
      int? vendorId,
      int? deviceId,
      int? revisionId,
    })? benchmarkLookupWithHint,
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

    final mobileHint = isMobileHint ?? isMobile;

    late final Future<GpuPerformanceInfo?> future;
    future = () async {
      RendererGpuInfo? gpuInfo;
      if (rendererInfoProvider != null) {
        gpuInfo = await rendererInfoProvider();
      } else if (rendererProvider != null) {
        final name = (await rendererProvider())?.trim();
        if (name != null && name.isNotEmpty) {
          gpuInfo = RendererGpuInfo(name: name);
        }
      } else {
        gpuInfo = await getRendererGpuInfo();
      }

      if (gpuInfo == null ||
          (gpuInfo.name.isEmpty &&
              gpuInfo.vendorId == null &&
              gpuInfo.deviceId == null)) {
        return null;
      }

      try {
        final LookupGpuBenchmarkResponse response;
        if (benchmarkLookupWithHint != null) {
          response = await benchmarkLookupWithHint(
            gpuInfo.name,
            isMobileHint: mobileHint,
            vendorId: gpuInfo.vendorId,
            deviceId: gpuInfo.deviceId,
            revisionId: gpuInfo.revision,
          );
        } else if (benchmarkLookup != null) {
          response = await benchmarkLookup(
            gpuInfo.name,
            isMobileHint: mobileHint,
          );
        } else {
          response = await lookupGpuBenchmark(
            gpuInfo.name,
            isMobileHint: mobileHint,
            vendorId: gpuInfo.vendorId,
            deviceId: gpuInfo.deviceId,
            revisionId: gpuInfo.revision,
          );
        }
        final info = GpuPerformanceInfo(
          rendererName: gpuInfo.name.isNotEmpty
              ? gpuInfo.name
              : (response.matchedKey ?? ''),
          matchedKey: response.matchedKey,
          status: response.status,
          score: response.score,
          onscreenFps: response.onscreenFps,
          tier: response.tier,
          confidencePct: response.confidencePct,
          isImputed: response.isImputed,
          quirks: response.quirks,
          vendorId: gpuInfo.vendorId,
          deviceId: gpuInfo.deviceId,
          revision: gpuInfo.revision,
        );
        _cachedPerformance = info;
        return info;
      } catch (_) {
        return GpuPerformanceInfo(
          rendererName: gpuInfo.name,
          status: GpuMatchStatus.notFound,
          isImputed: false,
          vendorId: gpuInfo.vendorId,
          deviceId: gpuInfo.deviceId,
          revision: gpuInfo.revision,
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

  /// Queries the host platform for renderer GPU identity including optional
  /// PCI vendor/device/revision IDs. Tries `getRendererGpuInfo` first and falls
  /// back cleanly to `getRendererGpu` on macOS, Android, or older platform
  /// runners where `getRendererGpuInfo` is not implemented.
  static Future<RendererGpuInfo?> getRendererGpuInfo({
    MethodChannel? channel,
  }) async {
    final target = channel ?? _defaultChannel;
    try {
      final raw = await target.invokeMapMethod<String, Object?>(
        'getRendererGpuInfo',
      );
      if (raw != null) {
        final name = (raw['name'] as String?)?.trim() ?? '';
        final vendorId = _asInt(raw['vendorId']);
        final deviceId = _asInt(raw['deviceId']);
        final revision = _asInt(raw['revision']);
        if (name.isNotEmpty || vendorId != null || deviceId != null) {
          return RendererGpuInfo(
            name: name,
            vendorId: vendorId,
            deviceId: deviceId,
            revision: revision,
          );
        }
        return null;
      }
    } on MissingPluginException {
      // Fall through to legacy `getRendererGpu` (macOS/Android/older runners).
    } on PlatformException {
      return null;
    }

    final legacyName = await getRendererGpu(channel: target);
    if (legacyName == null) {
      return null;
    }
    return RendererGpuInfo(name: legacyName);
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

  static int? _asInt(Object? value) {
    if (value is int) {
      return value;
    }
    if (value is num) {
      return value.toInt();
    }
    return null;
  }
}
