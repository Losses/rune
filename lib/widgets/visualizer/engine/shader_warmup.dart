import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show visibleForTesting;

import '../../../constants/configurations.dart';
import '../../../providers/visualizer_tier.dart';
import '../../../utils/rune_log.dart';
import '../../../utils/settings_manager.dart';
import 'scene_spec.dart';
import 'scenes/scene_registry.dart';
import 'shader_graph_renderer.dart';

/// File name for standalone shader warmup persistence, isolated from `rune.gs`
/// so the `--warmup-shaders` subprocess and main process never race on shared
/// user settings.
const kShaderWarmupStateFileName = 'shader_warmup_state.json';

/// Persistence backend for shader warmup progress.
abstract interface class ShaderWarmupStateStore {
  /// Reads the latest persisted warmup progress payload directly from storage.
  Future<String?> readRaw();

  /// Persists the warmup progress payload atomically.
  Future<void> writeRaw(String value);
}

/// Standalone file-backed warmup state store stored alongside `rune.gs`.
///
/// Every [readRaw] reads directly from disk and every [writeRaw] writes to a
/// unique temp file with `flush: true` before atomically renaming into place,
/// so separate processes always observe fresh state without touching `rune.gs`.
class FileShaderWarmupStateStore implements ShaderWarmupStateStore {
  FileShaderWarmupStateStore({
    Future<String> Function()? directoryPathProvider,
    this.fileName = kShaderWarmupStateFileName,
  }) : _directoryPathProvider = directoryPathProvider ?? getSettingsPath;

  final Future<String> Function() _directoryPathProvider;
  final String fileName;

  Future<void> _writeQueue = Future<void>.value();
  int _tmpSeq = 0;

  Future<String> _resolveFilePath() async {
    final dirPath = await _directoryPathProvider();
    return '$dirPath${Platform.pathSeparator}$fileName';
  }

  @override
  Future<String?> readRaw() async {
    final path = await _resolveFilePath();
    final file = File(path);
    if (!await file.exists()) return null;

    const delaysMs = <int>[20, 50, 100, 200];
    for (var attempt = 0; ; attempt++) {
      try {
        final content = await file.readAsString();
        return content.isEmpty ? null : content;
      } on PathNotFoundException {
        return null;
      } on FileSystemException catch (e) {
        if (attempt >= delaysMs.length) {
          warn$('Failed to read shader warmup state $path: $e');
          return null;
        }
        await Future<void>.delayed(Duration(milliseconds: delaysMs[attempt]));
      }
    }
  }

  @override
  Future<void> writeRaw(String value) {
    final next = _writeQueue.then((_) => _writeAtomically(value));
    _writeQueue = next.catchError((Object e) {
      warn$('Failed to write shader warmup state $fileName: $e');
    });
    return next;
  }

  Future<void> _writeAtomically(String value) async {
    final dirPath = await _directoryPathProvider();
    final dir = Directory(dirPath);
    if (!await dir.exists()) {
      await dir.create(recursive: true);
    }
    final targetPath = '$dirPath${Platform.pathSeparator}$fileName';
    final tmpPath = '$targetPath.tmp.$pid.${_tmpSeq++}';
    final tmpFile = File(tmpPath);
    try {
      await tmpFile.writeAsBytes(utf8.encode(value), flush: true);
      await _renameWithRetry(tmpFile, targetPath);
    } catch (_) {
      try {
        if (await tmpFile.exists()) {
          await tmpFile.delete();
        }
      } catch (_) {}
      rethrow;
    }
  }

  Future<void> _renameWithRetry(File tmpFile, String targetPath) async {
    const delaysMs = <int>[15, 40, 80, 150];
    for (var attempt = 0; ; attempt++) {
      try {
        await tmpFile.rename(targetPath);
        return;
      } on FileSystemException {
        if (attempt >= delaysMs.length) rethrow;
        await Future<void>.delayed(Duration(milliseconds: delaysMs[attempt]));
      }
    }
  }
}

class _SettingsWarmupStateStore implements ShaderWarmupStateStore {
  _SettingsWarmupStateStore(this._settings);

  final SettingsManager _settings;

  @override
  Future<String?> readRaw() =>
      _settings.getValue<String>(kVisualizerShadersWarmedKey);

  @override
  Future<void> writeRaw(String value) =>
      _settings.setValue<String>(kVisualizerShadersWarmedKey, value);
}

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
/// on. Each compiled shader is remembered per build and GPU tier in a
/// dedicated warmup state file right away, so a later scan resumes where
/// an interrupted run stopped instead of starting over.
class VisualizerShaderWarmup {
  VisualizerShaderWarmup._(this._settings, this._stateStore);

  static final FileShaderWarmupStateStore _defaultStateStore =
      FileShaderWarmupStateStore();

  /// The app-wide warmup, wired to library scans in `main.dart`.
  static final VisualizerShaderWarmup instance = VisualizerShaderWarmup._(
    SettingsManager(),
    _defaultStateStore,
  );

  /// A warmup with its own [SettingsManager] and optional [stateStore], for
  /// tests.
  @visibleForTesting
  factory VisualizerShaderWarmup.forTesting(
    SettingsManager settings, {
    ShaderWarmupStateStore? stateStore,
  }) => VisualizerShaderWarmup._(
    settings,
    stateStore ?? _SettingsWarmupStateStore(settings),
  );

  final SettingsManager _settings;
  final ShaderWarmupStateStore _stateStore;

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

  static Future<void> _markQueue = Future<void>.value();

  /// Returns the persisted warmed assets for [tier] and [buildSignature], plus
  /// whether a legacy complete marker covers every shader of that signature.
  static Future<({Set<String> assets, bool complete})> readWarmedAssets({
    required VisualizerTier tier,
    required String buildSignature,
    ShaderWarmupStateStore? stateStore,
  }) async {
    final warmupStore = stateStore ?? _defaultStateStore;
    final signature = signatureFor(buildSignature, tier);
    final progress = _decodeProgress(await warmupStore.readRaw());
    if (progress == null || progress.signature != signature) {
      return (assets: <String>{}, complete: false);
    }
    return (assets: Set<String>.from(progress.assets), complete: progress.complete);
  }

  /// Whether every shader in [assets] is already recorded as warmed for [tier]
  /// and [buildSignature] in [stateStore].
  static Future<bool> areAssetsWarmedFor({
    required Iterable<String> assets,
    required VisualizerTier tier,
    required String buildSignature,
    ShaderWarmupStateStore? stateStore,
  }) async {
    final requiredList = assets.toList(growable: false);
    if (requiredList.isEmpty) return true;
    final state = await readWarmedAssets(
      tier: tier,
      buildSignature: buildSignature,
      stateStore: stateStore,
    );
    return state.complete || requiredList.every(state.assets.contains);
  }

  /// Merges [assets] into the persisted warmed set for [tier] and
  /// [buildSignature] in [stateStore]. Serialized so concurrent parent-side
  /// completions from parallel workers never clobber each other.
  static Future<void> markAssetsWarmed({
    required VisualizerTier tier,
    required String buildSignature,
    required Iterable<String> assets,
    ShaderWarmupStateStore? stateStore,
  }) {
    final toAdd = assets.where((a) => a.isNotEmpty).toList(growable: false);
    if (toAdd.isEmpty) return Future<void>.value();
    final warmupStore = stateStore ?? _defaultStateStore;
    final signature = signatureFor(buildSignature, tier);
    final next = _markQueue.then((_) async {
      final progress = _decodeProgress(await warmupStore.readRaw());
      if (progress != null &&
          progress.signature == signature &&
          progress.complete) {
        return;
      }
      final merged = progress != null && progress.signature == signature
          ? Set<String>.from(progress.assets)
          : <String>{};
      final before = merged.length;
      merged.addAll(toAdd);
      if (merged.length == before && progress?.signature == signature) {
        return;
      }
      await warmupStore.writeRaw(_encodeProgress(signature, merged));
    });
    _markQueue = next.catchError((Object e) {
      warn$('Failed to persist warmed shader assets: $e');
    });
    return next;
  }

  /// The deduplicated shader assets required to render [spec] at [tier],
  /// matching [ShaderGraphRenderer.prepareScene].
  static List<String> requiredAssetsForScene(
    SceneSpec spec, {
    required VisualizerTier tier,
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
    for (final PassSpec pass in spec.passes) {
      if (pass.minTier.number <= tier.number) {
        add(pass.shaderAssetForTier(tier));
      }
    }
    return assets;
  }

  /// Whether every shader needed for [tier] and [buildSignature] is already
  /// recorded as warmed in [stateStore].
  static Future<bool> isWarmedFor({
    required VisualizerTier tier,
    required Set<String> disabledScenePaths,
    required String buildSignature,
    SettingsManager? settings,
    ShaderWarmupStateStore? stateStore,
  }) async {
    final settingsStore = settings ?? SettingsManager();
    final warmupStore = stateStore ?? _defaultStateStore;
    final signature = signatureFor(buildSignature, tier);
    final assets = shaderAssetsForTier(
      tier,
      disabledScenePaths,
      lastScenePath: await settingsStore.getValue<String>(
        kVisualizerLastSceneKey,
      ),
    );
    final progress = _decodeProgress(await warmupStore.readRaw());
    return progress != null &&
        progress.signature == signature &&
        (progress.complete || assets.every(progress.assets.contains));
  }

  /// Starts compiling the shaders [tier] may draw, skipping the ones already
  /// warmed for this build and tier. When [assets] is non-empty (targeted
  /// worker mode), compiles only those requested assets in order and does not
  /// read or write `shader_warmup_state.json`. Safe to call again while a run
  /// is in progress: a run for a different signature replaces it, one for the
  /// same signature is left alone.
  Future<void> start({
    required VisualizerTier tier,
    required Set<String> disabledScenePaths,
    required String buildSignature,
    List<String>? assets,
    ShaderWarmupProgressCallback? onProgress,
  }) async {
    final signature = signatureFor(buildSignature, tier);
    final targeted = assets != null && assets.isNotEmpty;
    final List<String> resolvedAssets;
    if (targeted) {
      final seen = <String>{};
      resolvedAssets = <String>[];
      for (final asset in assets) {
        final trimmed = asset.trim();
        if (trimmed.isNotEmpty && seen.add(trimmed)) {
          resolvedAssets.add(trimmed);
        }
      }
      if (resolvedAssets.isEmpty) return;
    } else {
      resolvedAssets = shaderAssetsForTier(
        tier,
        disabledScenePaths,
        lastScenePath: await _settings.getValue<String>(kVisualizerLastSceneKey),
      );
      final progress = _decodeProgress(await _stateStore.readRaw());
      if (progress != null &&
          progress.signature == signature &&
          (progress.complete || resolvedAssets.every(progress.assets.contains))) {
        return;
      }
    }
    if (_running) {
      if (_activeSignature == signature && !targeted) return;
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
      assets: resolvedAssets,
      signature: signature,
      persistState: !targeted,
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
    required bool persistState,
    ShaderWarmupProgressCallback? onProgress,
  }) async {
    final Set<String> warmed;
    final List<String> remaining;
    if (persistState) {
      // Re-read after a replaced run wound down: it may have persisted more
      // shaders since `start` checked.
      final progress = _decodeProgress(await _stateStore.readRaw());
      if (progress != null &&
          progress.signature == signature &&
          progress.complete) {
        return;
      }
      warmed = progress != null && progress.signature == signature
          ? progress.assets
          : <String>{};
      remaining = assets.where((asset) => !warmed.contains(asset)).toList();
    } else {
      warmed = <String>{};
      remaining = List<String>.from(assets);
    }
    if (remaining.isEmpty) return;
    final total = assets.length;
    var completed = total - remaining.length;
    if (persistState) {
      onProgress?.call(completed, total, remaining.first);
    }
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
          // Persist each compiled shader at once in standalone mode, so an
          // interrupted run loses at most the shader in flight. Targeted
          // workers leave state persistence to the parent coordinator.
          warmed.add(asset);
          completed += 1;
          onProgress?.call(completed, total, asset);
          if (persistState) {
            await _stateStore.writeRaw(_encodeProgress(signature, warmed));
          }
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
