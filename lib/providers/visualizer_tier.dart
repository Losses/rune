import 'dart:async';
import 'dart:io' show Platform;
import 'dart:math' as math;
import 'dart:ui' show Size;

import 'package:flutter/foundation.dart';

import '../bindings/bindings.dart';
import '../constants/configurations.dart';
import '../utils/gpu_info.dart';
import '../utils/platform.dart';
import '../utils/settings_manager.dart';
import '../widgets/visualizer/visualizer_render_size.dart';

/// Performance tier controlling visualizer shader resolution, pass count, and
/// raymarching complexity.
enum VisualizerTier {
  /// Ultra-light profile for embedded GPUs (Mali-G52/Panfrost, weak mobile).
  t0,

  /// Low-end mobile or integrated laptop GPU.
  t1,

  /// Mid-range mobile or Apple Silicon / mainstream desktop GPU.
  t2,

  /// High-end discrete desktop GPU.
  t3;

  /// Numeric index (`0..=3`) matching `GpuInfo.cachedTier` and shader `uTierInfo.x`.
  int get number => index;

  /// Short label shown in the Visualizer Lab switcher (`T0`..`T3`).
  String get shortLabel => 'T$index';

  /// Normalized scene quality (`frame.quality`) associated with this tier.
  double get frameQuality => switch (this) {
    VisualizerTier.t0 => 0.15,
    VisualizerTier.t1 => 0.45,
    VisualizerTier.t2 => 0.75,
    VisualizerTier.t3 => 1.0,
  };

  /// The device tier sent to Rust (`SetVisualizerViewportRequest`), which paces
  /// the engine at the tier's target fps and sets the scenes' detail budgets.
  VisualizerDeviceTier get wireTier => switch (this) {
    VisualizerTier.t0 => VisualizerDeviceTier.t0,
    VisualizerTier.t1 => VisualizerDeviceTier.t1,
    VisualizerTier.t2 => VisualizerDeviceTier.t2,
    VisualizerTier.t3 => VisualizerDeviceTier.t3,
  };

  /// Storage string persisted in [SettingsManager].
  String get storageValue => name;

  /// Parse from persisted string (`t0`..`t3`).
  static VisualizerTier? fromStorage(String? value) {
    return switch (value) {
      't0' => VisualizerTier.t0,
      't1' => VisualizerTier.t1,
      't2' => VisualizerTier.t2,
      't3' => VisualizerTier.t3,
      _ => null,
    };
  }

  /// Map raw `GpuInfo` integer tier (`0..=3`) to [VisualizerTier].
  static VisualizerTier fromInt(int raw) {
    if (raw <= 0) return VisualizerTier.t0;
    if (raw == 1) return VisualizerTier.t1;
    if (raw == 2) return VisualizerTier.t2;
    return VisualizerTier.t3;
  }
}

/// Immutable rendering budget associated with a [VisualizerTier].
@immutable
class TierProfile {
  const TierProfile({
    required this.tier,
    required this.renderScale,
    required this.maxWidth,
    required this.maxHeight,
    required this.targetFps,
    required this.bloomLevels,
    required this.maxRaymarchSteps,
    required this.enableTrailPasses,
    required this.enableDoF,
    required this.enableHdrPipeline,
    required this.rcasStrength,
    required this.maxPassCount,
  });

  final VisualizerTier tier;
  final double renderScale;
  final int maxWidth;
  final int maxHeight;

  /// Frames per second the visualizer draws. A 60 Hz screen changes the
  /// picture only every 16.7 ms, so the rate divides 60 (20, 30, 60): a rate
  /// between those would draw every second or third refresh unevenly.
  final int targetFps;
  final int bloomLevels;
  final int maxRaymarchSteps;
  final bool enableTrailPasses;
  final bool enableDoF;
  final bool enableHdrPipeline;
  final double rcasStrength;
  final int maxPassCount;

  /// Whether this tier uses AB-frame offscreen time-slicing when the native GL
  /// renderer downscales into an offscreen scene FBO: VSync A renders the
  /// low-res scene and flushes without presenting; VSync B runs upscale/post
  /// and presents, yielding 30 presented fps from 60 Hz VSync ticks.
  bool get supportsAbTimeSlicing =>
      tier == VisualizerTier.t0 && targetFps == 30;

  static const Set<String> _abTimeSlicedGlScenes = {
    'armillary',
    'bellamy',
    'crtwall',
    'emojitunnel',
    'growth',
    'neonstreet',
    'paperclip',
    'toriisea',
  };

  static final RegExp _sceneIdSeparatorPattern = RegExp(r'[\s\-_]');

  /// Whether T0 AB-frame offscreen time-slicing activates for [sceneId].
  ///
  /// Only enabled on T0 for the 8 native GL scenes that render into a
  /// downscaled offscreen scene FBO (`out_w < width || out_h < height`).
  /// `meadow`, `validation`, and non-GL/unknown scenes never defer Phase A and
  /// must stay on 30 fps `TierFramePace.shared`.
  bool usesAbTimeSlicingForScene(String? sceneId) {
    if (!supportsAbTimeSlicing || sceneId == null) {
      return false;
    }
    var normalized = sceneId.trim().toLowerCase();
    if (normalized.startsWith('builtin:')) {
      normalized = normalized.substring('builtin:'.length);
    }
    normalized = normalized.replaceAll(_sceneIdSeparatorPattern, '');
    return _abTimeSlicedGlScenes.contains(normalized);
  }

  /// Whether the native GL renderer executes non-pixel-art scenes internally
  /// at `0.5x` and upscales 2x on GPU (`SceneCnn`), so Dart supplies the
  /// tier-capped display target texture (1024x768 on T0, 1920x1080 on T1)
  /// instead of shrinking the Flutter texture.
  bool get usesGlInternalHalfRes =>
      tier == VisualizerTier.t0 || tier == VisualizerTier.t1;

  static const TierProfile t0Profile = TierProfile(
    tier: VisualizerTier.t0,
    renderScale: 0.50,
    maxWidth: 1024,
    maxHeight: 768,
    targetFps: 30,
    bloomLevels: 0,
    maxRaymarchSteps: 16,
    enableTrailPasses: false,
    enableDoF: false,
    enableHdrPipeline: false,
    rcasStrength: 0.25,
    maxPassCount: 2,
  );

  static const TierProfile t1Profile = TierProfile(
    tier: VisualizerTier.t1,
    renderScale: 0.50,
    maxWidth: 1920,
    maxHeight: 1080,
    targetFps: 30,
    bloomLevels: 0,
    maxRaymarchSteps: 28,
    enableTrailPasses: true,
    enableDoF: false,
    enableHdrPipeline: false,
    rcasStrength: 0.20,
    maxPassCount: 5,
  );

  static const TierProfile t2Profile = TierProfile(
    tier: VisualizerTier.t2,
    renderScale: 0.85,
    maxWidth: 1600,
    maxHeight: 900,
    targetFps: 60,
    bloomLevels: 2,
    maxRaymarchSteps: 48,
    enableTrailPasses: true,
    enableDoF: true,
    enableHdrPipeline: true,
    rcasStrength: 0.15,
    maxPassCount: 6,
  );

  static const TierProfile t3Profile = TierProfile(
    tier: VisualizerTier.t3,
    renderScale: 1.0,
    maxWidth: 1920,
    maxHeight: 1080,
    targetFps: 60,
    bloomLevels: 3,
    maxRaymarchSteps: 64,
    enableTrailPasses: true,
    enableDoF: true,
    enableHdrPipeline: true,
    rcasStrength: 0.0,
    maxPassCount: 8,
  );

  /// Compute the tier-scaled, aspect-preserving target texture dimensions,
  /// capped at both the 1920x1080 ceiling and this tier's `(maxWidth, maxHeight)`.
  ///
  /// For T0 and T1 (`usesGlInternalHalfRes`), returns the display-sized target
  /// texture (capped at 1024x768 on T0, 1920x1080 on T1) so
  /// `GlVisualizerRenderer` renders internally at `0.5x` and upscales 2x via
  /// `SceneCnn` (with AB-frame time-slicing on T0).
  (int, int) resolveRenderSize(Size logicalSize, double devicePixelRatio) {
    final (baseW, baseH) = visualizerRenderSize(logicalSize, devicePixelRatio);
    final scale = usesGlInternalHalfRes ? 1.0 : renderScale.clamp(0.25, 1.0);
    final scaledW = baseW * scale;
    final scaledH = baseH * scale;
    final fit = math.min(
      1.0,
      math.min(maxWidth / scaledW, maxHeight / scaledH),
    );
    final width = ((scaledW * fit).round() & ~1).clamp(64, maxWidth);
    final height = ((scaledH * fit).round() & ~1).clamp(36, maxHeight);
    return (width, height);
  }

  static TierProfile forTier(VisualizerTier tier) {
    return switch (tier) {
      VisualizerTier.t0 => t0Profile,
      VisualizerTier.t1 => t1Profile,
      VisualizerTier.t2 => t2Profile,
      VisualizerTier.t3 => t3Profile,
    };
  }
}

/// Live performance telemetry reported by the shader graph renderer.
@immutable
class VisualizerPerfStats {
  const VisualizerPerfStats({
    required this.fps,
    required this.frameMs,
    required this.renderScale,
    required this.activePasses,
    required this.effectiveTier,
  });

  final double fps;
  final double frameMs;
  final double renderScale;
  final int activePasses;
  final VisualizerTier effectiveTier;
}

/// Resolves automatic GPU tiering from [GpuInfo], persists manual tier overrides,
/// and broadcasts live shader graph performance metrics to Settings & Lab UIs.
class VisualizerTierProvider extends ChangeNotifier {
  VisualizerTierProvider({
    SettingsManager? settingsManager,
    bool autoLoad = true,
  }) : _settings = settingsManager ?? SettingsManager() {
    if (autoLoad) {
      unawaited(_init());
    }
  }

  final SettingsManager _settings;
  VisualizerTier _autoTier = defaultPlatformTier();
  VisualizerTier? _overrideTier;
  VisualizerPerfStats? _perfStats;
  String? _gpuName;

  /// Conservative fallback tier used before [GpuInfo.getPerformance] resolves.
  static VisualizerTier defaultPlatformTier() {
    if (isMobile) {
      return VisualizerTier.t1;
    }
    if (!kIsWeb &&
        Platform.isLinux &&
        (Platform.version.contains('arm64') ||
            Platform.version.contains('aarch64'))) {
      return VisualizerTier.t0;
    }
    return VisualizerTier.t2;
  }

  /// Platform-detected automatic tier (`GpuInfo` or conservative fallback).
  VisualizerTier get autoTier => _autoTier;

  /// User or Lab manual override (`null` means Auto).
  VisualizerTier? get overrideTier => _overrideTier;

  /// Active tier currently governing shader execution.
  VisualizerTier get effectiveTier => _overrideTier ?? _autoTier;

  /// Active [TierProfile] parameters for [effectiveTier].
  TierProfile get profile => TierProfile.forTier(effectiveTier);

  /// Latest smoothed render metrics, or `null` when idle.
  VisualizerPerfStats? get perfStats => _perfStats;

  /// Resolved GPU renderer string, if queried.
  String? get gpuName => _gpuName;

  Future<void> _init() async {
    final saved = await _settings.getValue<String>(kVisualizerTierOverrideKey);
    final parsed = VisualizerTier.fromStorage(saved);
    var changed = false;
    if (parsed != _overrideTier) {
      _overrideTier = parsed;
      changed = true;
    }
    final cached = GpuInfo.cachedPerformance;
    if (cached != null) {
      _applyGpuInfo(cached);
      changed = true;
    }
    if (changed) notifyListeners();

    final info = await GpuInfo.getPerformance();
    if (info != null) {
      final beforeAuto = _autoTier;
      final beforeName = _gpuName;
      _applyGpuInfo(info);
      if (beforeAuto != _autoTier || beforeName != _gpuName) {
        notifyListeners();
      }
    }
  }

  void _applyGpuInfo(GpuPerformanceInfo info) {
    _gpuName = info.rendererName;
    if (info.tier != null) {
      _autoTier = VisualizerTier.fromInt(info.tier!);
    }
  }

  /// Set or clear the persisted Tier override (`null` returns to Auto).
  Future<void> setOverride(VisualizerTier? tier) async {
    if (_overrideTier == tier) return;
    _overrideTier = tier;
    notifyListeners();
    if (tier == null) {
      await _settings.removeValue(kVisualizerTierOverrideKey);
    } else {
      await _settings.setValue<String>(
        kVisualizerTierOverrideKey,
        tier.storageValue,
      );
    }
  }

  /// Seed auto tier in tests without invoking platform channels.
  @visibleForTesting
  void setAutoTierForTesting(VisualizerTier tier) {
    _autoTier = tier;
    notifyListeners();
  }

  /// Update live frame timing statistics from the active renderer.
  void updatePerfStats(VisualizerPerfStats? stats) {
    _perfStats = stats;
    notifyListeners();
  }
}
