import 'dart:async';
import 'dart:convert';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show visibleForTesting;

import '../../../constants/configurations.dart';
import '../../../providers/visualizer_tier.dart';
import '../../../utils/rune_log.dart';
import '../../../utils/settings_manager.dart';
import 'scene_spec.dart';
import 'scenes/scene_registry.dart';
import 'shader_graph_renderer.dart';

/// Callback notified as individual shaders compile during a warmup pass.
typedef ShaderWarmupProgressCallback =
    void Function(int completed, int total, String asset);

/// Compiles the visualizer's shaders ahead of time, while the user is already
/// waiting on something else: a library scan. Drawing each shader once at 1x1
/// makes the GPU (ANGLE/FXC/Metal/Vulkan pipeline cache) compile it, so the
/// first scene on screen does not stutter on the first frames.
///
/// The run starts when a scan starts and is cancelled the moment the scan
/// ends (`cancel`), so no compilation work outlives the wait it piggybacks
/// on. Each compiled shader is remembered per build and GPU tier in
/// [kVisualizerShadersWarmedKey] right away, so a later scan resumes where
/// an interrupted run stopped instead of starting over.
class VisualizerShaderWarmup {
  VisualizerShaderWarmup._(this._settings);

  /// The app-wide warmup, wired to library scans in `main.dart`.
  static final VisualizerShaderWarmup instance = VisualizerShaderWarmup._(
    SettingsManager(),
  );

  /// A warmup with its own [SettingsManager], for tests.
  @visibleForTesting
  factory VisualizerShaderWarmup.forTesting(SettingsManager settings) =>
      VisualizerShaderWarmup._(settings);

  final SettingsManager _settings;

  bool _cancelled = false;
  bool _running = false;
  String? _activeSignature;
  Future<void>? _activeRun;

  /// How long to yield to the UI event loop between two shaders, so a scan
  /// stays responsive while the warmup runs.
  @visibleForTesting
  Duration pauseBetweenShaders = const Duration(milliseconds: 50);

  /// Replaces the load-bind-draw step of one shader, for tests: called with
  /// the asset to compile, how many sampler slots the shader declares, and
  /// the shared 1x1 fallback image to bind to them.
  @visibleForTesting
  Future<void> Function(String asset, int samplerCount, ui.Image fallbackImage)?
  compileAssetOverride;

  /// Whether a warmup run is in progress.
  bool get isRunning => _running;

  /// The stored warmup signature for [buildSignature] and [tier].
  static String signatureFor(String buildSignature, VisualizerTier tier) =>
      '$buildSignature:${tier.name}';

  /// The persisted progress: the signature it belongs to, the shader assets
  /// already compiled for it, and whether it is a legacy marker meaning every
  /// shader of that signature was warmed.
  static ({String signature, Set<String> assets, bool complete})?
  _decodeProgress(String? stored) {
    if (stored == null) return null;
    Object? decoded;
    try {
      decoded = jsonDecode(stored);
    } on FormatException {
      decoded = null;
    }
    if (decoded is Map<String, Object?>) {
      final signature = decoded['signature'];
      final assets = decoded['assets'];
      if (signature is String && assets is List) {
        return (
          signature: signature,
          assets: assets.whereType<String>().toSet(),
          complete: false,
        );
      }
      return null;
    }
    // Before per-shader progress, the key held the plain signature string
    // once every shader was warmed.
    return (signature: stored, assets: <String>{}, complete: true);
  }

  static String _encodeProgress(String signature, Set<String> assets) =>
      jsonEncode({'signature': signature, 'assets': assets.toList()});

  /// Whether every shader needed for [tier] and [buildSignature] is already
  /// recorded as warmed in [settings].
  static Future<bool> isWarmedFor({
    required VisualizerTier tier,
    required Set<String> disabledScenePaths,
    required String buildSignature,
    SettingsManager? settings,
  }) async {
    final store = settings ?? SettingsManager();
    final signature = signatureFor(buildSignature, tier);
    final assets = shaderAssetsForTier(
      tier,
      disabledScenePaths,
      lastScenePath: await store.getValue<String>(kVisualizerLastSceneKey),
    );
    final progress = _decodeProgress(
      await store.getValue<String>(kVisualizerShadersWarmedKey),
    );
    return progress != null &&
        progress.signature == signature &&
        (progress.complete || assets.every(progress.assets.contains));
  }

  /// Starts compiling the shaders [tier] may draw, skipping the ones already
  /// warmed for this build and tier. Safe to call again while a run is in
  /// progress: a run for a different signature replaces it, one for the same
  /// signature is left alone.
  Future<void> start({
    required VisualizerTier tier,
    required Set<String> disabledScenePaths,
    required String buildSignature,
    ShaderWarmupProgressCallback? onProgress,
  }) async {
    final signature = signatureFor(buildSignature, tier);
    final assets = shaderAssetsForTier(
      tier,
      disabledScenePaths,
      lastScenePath: await _settings.getValue<String>(kVisualizerLastSceneKey),
    );
    final progress = _decodeProgress(
      await _settings.getValue<String>(kVisualizerShadersWarmedKey),
    );
    if (progress != null &&
        progress.signature == signature &&
        (progress.complete || assets.every(progress.assets.contains))) {
      return;
    }
    if (_running) {
      if (_activeSignature == signature) return;
      // A different warmup is in flight: stop it and let it wind down first.
      _cancelled = true;
      final previous = _activeRun;
      if (previous != null) await previous;
    }
    _cancelled = false;
    _running = true;
    _activeSignature = signature;
    final run = _warmUp(
      tier: tier,
      assets: assets,
      signature: signature,
      onProgress: onProgress,
    );
    _activeRun = run;
    try {
      await run;
    } finally {
      if (identical(_activeRun, run)) {
        _activeRun = null;
        _activeSignature = null;
        _running = false;
      }
    }
  }

  /// Stops the current run immediately: no further shader is compiled after
  /// the one in flight. Shaders already compiled stay persisted, so the next
  /// run resumes with the remaining ones.
  void cancel() {
    _cancelled = true;
  }

  /// Scenes whose FXC compilation dominates a cold warmup (minutes each on
  /// ANGLE/D3D11); they compile last so even a short run warms every fast
  /// scene first, unless one of them is the scene the user resumes.
  static const Set<String> _slowSceneIds = {
    'crt_wall',
    'neon_street',
    'paperclip',
  };

  /// The shader assets [tier] may draw, deduplicated and in a stable order:
  /// the composite pass, the bloom passes when the tier's profile has them,
  /// then every pass of every built-in scene that is not disabled and whose
  /// [PassSpec.minTier] the tier reaches, each resolved to the asset the tier
  /// actually uses ([PassSpec.shaderAssetForTier]). The scene of
  /// [lastScenePath] compiles first, so even a scan too short to reach the
  /// tail warms the scene the user resumes; the other slow scenes come last
  /// so a short run still warms every fast scene before them.
  static List<String> shaderAssetsForTier(
    VisualizerTier tier,
    Set<String> disabledScenePaths, {
    String? lastScenePath,
  }) {
    final assets = <String>[];
    final seen = <String>{};
    void add(String asset) {
      if (seen.add(asset)) {
        assets.add(asset);
      }
    }

    add(kCompositeShaderAsset);
    final profile = TierProfile.forTier(tier);
    if (profile.enableHdrPipeline && profile.bloomLevels > 0) {
      add(kBloomShaderAsset);
      add(kBloomUpShaderAsset);
    }
    final lastScene = _builtInSceneForPath(lastScenePath);
    final scenes = [
      if (lastScene != null) lastScene,
      ...SceneRegistry.all.where(
        (spec) => spec != lastScene && !_slowSceneIds.contains(spec.id),
      ),
      ...SceneRegistry.all.where(
        (spec) => spec != lastScene && _slowSceneIds.contains(spec.id),
      ),
    ];
    for (final spec in scenes) {
      // The scene list's paths are the Rust locations, `builtin:<name>` for a
      // built-in scene, where the name is the scene's display name.
      if (disabledScenePaths.contains('builtin:${spec.displayName}')) {
        continue;
      }
      for (final PassSpec pass in spec.passes) {
        if (pass.minTier.number <= tier.number) {
          add(pass.shaderAssetForTier(tier));
        }
      }
    }
    return assets;
  }

  static SceneSpec? _builtInSceneForPath(String? path) {
    if (path == null) return null;
    for (final spec in SceneRegistry.all) {
      if ('builtin:${spec.displayName}' == path) return spec;
    }
    return null;
  }

  /// How many `sampler2D` slots [asset] declares, from the [PassSpec.inputs]
  /// of the pass that uses it (or the fixed layout of the shared post passes).
  static int _samplerCountFor(String asset, VisualizerTier tier) {
    if (asset == kCompositeShaderAsset) {
      return 4; // uScene, uBloom, uHeld, uCover
    }
    if (asset == kBloomShaderAsset) {
      return 1; // uSource
    }
    if (asset == kBloomUpShaderAsset) {
      return 2; // uHigher, uLower
    }
    for (final spec in SceneRegistry.all) {
      for (final PassSpec pass in spec.passes) {
        if (pass.shaderAssetForTier(tier) == asset) {
          return pass.inputs.length;
        }
      }
    }
    return 1;
  }

  Future<void> _warmUp({
    required VisualizerTier tier,
    required List<String> assets,
    required String signature,
    ShaderWarmupProgressCallback? onProgress,
  }) async {
    // Re-read after a replaced run wound down: it may have persisted more
    // shaders since `start` checked.
    final progress = _decodeProgress(
      await _settings.getValue<String>(kVisualizerShadersWarmedKey),
    );
    if (progress != null &&
        progress.signature == signature &&
        progress.complete) {
      return;
    }
    final warmed = progress != null && progress.signature == signature
        ? progress.assets
        : <String>{};
    final remaining = assets.where((asset) => !warmed.contains(asset)).toList();
    if (remaining.isEmpty) return;
    final total = assets.length;
    var completed = total - remaining.length;
    onProgress?.call(completed, total, remaining.first);
    final ui.Image fallback;
    try {
      fallback = await _createFallbackImage();
    } catch (e) {
      warn$('Visualizer shader warmup: no fallback image, not warming: $e');
      return;
    }
    try {
      for (final asset in remaining) {
        if (_cancelled) return;
        final samplerCount = _samplerCountFor(asset, tier);
        try {
          final compile = compileAssetOverride;
          if (compile != null) {
            await compile(asset, samplerCount, fallback);
          } else {
            final program = await ui.FragmentProgram.fromAsset(asset);
            if (_cancelled) return;
            final shader = program.fragmentShader();
            for (var s = 0; s < samplerCount; s++) {
              shader.setImageSampler(s, fallback);
            }
            await _drawOnce(shader);
          }
          // Persist each compiled shader at once, so a cancelled or timed-out
          // run loses at most the shader in flight.
          warmed.add(asset);
          completed += 1;
          onProgress?.call(completed, total, asset);
          await _settings.setValue<String>(
            kVisualizerShadersWarmedKey,
            _encodeProgress(signature, warmed),
          );
        } catch (e) {
          // One bad shader must not stop the rest of the warmup.
          warn$('Visualizer shader warmup: could not compile $asset: $e');
        }
        if (_cancelled) return;
        // Yield to the UI event loop so the scan stays responsive.
        await Future<void>.delayed(pauseBetweenShaders);
      }
    } finally {
      fallback.dispose();
    }
  }

  /// A 1x1 opaque black image to bind to every sampler slot of a shader being
  /// warmed: its pixels are never read in a way that matters at 1x1.
  Future<ui.Image> _createFallbackImage() async {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawRect(
      const ui.Rect.fromLTWH(0, 0, 1, 1),
      ui.Paint()..color = const ui.Color(0xFF000000),
    );
    final picture = recorder.endRecording();
    try {
      return await picture.toImage(1, 1);
    } finally {
      picture.dispose();
    }
  }

  /// Draws [shader] into a 1x1 offscreen picture, which makes the GPU compile
  /// the shader's pipeline; the result is thrown away at once.
  Future<void> _drawOnce(ui.FragmentShader shader) async {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawRect(
      const ui.Rect.fromLTWH(0, 0, 1, 1),
      ui.Paint()
        ..shader = shader
        ..blendMode = ui.BlendMode.src,
    );
    final picture = recorder.endRecording();
    try {
      final img = await picture.toImage(1, 1);
      img.dispose();
    } finally {
      picture.dispose();
    }
  }
}
