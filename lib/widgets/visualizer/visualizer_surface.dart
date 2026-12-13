import 'dart:async';
import 'dart:io' show Platform;
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import '../../bindings/bindings.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/visualizer_tier.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/color_brightness.dart';
import '../../utils/rune_log.dart';
import '../../utils/warmup_shaders_mode.dart';
import 'engine/scene_spec.dart';
import 'engine/scenes/scene_registry.dart';
import 'engine/shader_graph_renderer.dart';
import 'engine/shader_warmup.dart';
import 'engine/tier_frame_pace.dart';
import 'engine/windows_shader_warmup_process.dart';
import 'visualizer_controller.dart';
import 'visualizer_loading_indicator.dart';
import 'visualizer_render_size.dart';

const int _engineTickFps = 60;

/// Opt-in compile-time or runtime feature flag enabling the native OpenGL
/// visualizer backend on Linux (`FlTextureGL`), Windows (ANGLE D3D11 +
/// `DxgiSharedHandle`), macOS (CGL Core Profile + `IOSurface`-backed
/// `CVPixelBuffer`), and Android (`SurfaceProducer` + native EGL/GLES 3.0)
/// for all 8 GPU scenes (`armillary`, `bellamy`, `crt_wall`, `emoji_tunnel`,
/// `growth`, `neon_street`, `paperclip`, `torii_sea`, plus `validation`).
/// Keeps [ShaderGraphRenderer] as the untouched default until Milestone 3
/// completes.
const bool _kNativeGlCompileFlag = bool.fromEnvironment('RUNE_NATIVE_GL');

bool _isNativeGlEnabled() {
  if (!Platform.isLinux &&
      !Platform.isWindows &&
      !Platform.isMacOS &&
      !Platform.isAndroid) {
    return false;
  }
  if (_kNativeGlCompileFlag) return true;
  return Platform.environment['RUNE_NATIVE_GL'] == '1';
}

const Set<String> _kSupportedNativeGlScenes = {
  'armillary',
  'bellamy',
  'crt_wall',
  'emoji_tunnel',
  'growth',
  'neon_street',
  'paperclip',
  'torii_sea',
  'validation',
};

String? _nativeGlSceneId(String? sceneId) {
  if (sceneId != null && _kSupportedNativeGlScenes.contains(sceneId)) {
    return sceneId;
  }
  final override = Platform.environment['RUNE_NATIVE_GL_SCENE'];
  if (override != null && _kSupportedNativeGlScenes.contains(override)) {
    return override;
  }
  return null;
}

/// Number of stable rendered frames required before clearing the startup crash
/// recovery pending marker for the active scene.
const int _stableFramesBeforeClearingPending = 20;

/// Coordinates whether the Rust visualizer engine should run
/// (`SetVisualizerVisibleRequest`) across both main-window [VisualizerSurface]s
/// and the desktop assistant.
///
/// The engine stays visible whenever either at least one [VisualizerSurface] is
/// mounted while the main window is visible, or the desktop assistant is open
/// and visible.
class VisualizerVisibilityCoordinator {
  static final VisualizerVisibilityCoordinator _instance =
      VisualizerVisibilityCoordinator._internal();
  factory VisualizerVisibilityCoordinator() => _instance;

  final void Function(bool visible) _sendVisible;
  int _activeSurfaces = 0;
  bool _isMainWindowVisible = true;
  bool _isAssistantVisible = false;
  bool? _lastSent;

  VisualizerVisibilityCoordinator._internal()
    : _sendVisible = _sendVisualizerVisible;

  @visibleForTesting
  VisualizerVisibilityCoordinator.forTesting({
    required void Function(bool visible) onVisibleChanged,
  }) : _sendVisible = onVisibleChanged;

  /// Whether the Rust visualizer engine should currently emit frames.
  bool get isEngineVisible =>
      (_activeSurfaces > 0 && _isMainWindowVisible) || _isAssistantVisible;

  void registerSurface({required bool windowVisible}) {
    _activeSurfaces += 1;
    _isMainWindowVisible = windowVisible;
    _sync();
  }

  void unregisterSurface() {
    if (_activeSurfaces > 0) _activeSurfaces -= 1;
    _sync();
  }

  void setMainWindowVisibility(bool isVisible) {
    if (_isMainWindowVisible == isVisible) return;
    _isMainWindowVisible = isVisible;
    _sync();
  }

  void setAssistantVisibility(bool isVisible) {
    if (_isAssistantVisible == isVisible) return;
    _isAssistantVisible = isVisible;
    _sync();
  }

  void _sync() {
    final visible = isEngineVisible;
    if (_lastSent == visible) return;
    _lastSent = visible;
    _sendVisible(visible);
  }

  static void _sendVisualizerVisible(bool visible) {
    SetVisualizerVisibleRequest(visible: visible).sendSignalToRust();
  }
}

/// Reconciles engine status errors and shader load failures onto
/// [VisualizerController.problem] so periodic status polls cannot clobber a
/// shader error and switching to a working scene or Cover Wall clears it.
class VisualizerProblemCoordinator {
  /// Creates a coordinator that publishes reconciled errors to [controller].
  VisualizerProblemCoordinator(this.controller);

  /// The controller whose `problem` and `waiting` notifiers are updated.
  final VisualizerController controller;
  String? _engineError;
  String? _shaderError;
  SceneSpec? _activeSpec;
  VisualizerTier _activeTier = VisualizerTier.t2;

  /// Sets or clears the latest error reported by the Rust visualizer engine.
  void setEngineError(String? error) {
    if (_engineError == error) return;
    _engineError = error;
    _sync();
  }

  /// Sets or clears the active scene's shader load error.
  void setShaderError(String? error) {
    if (_shaderError == error) return;
    _shaderError = error;
    _sync();
  }

  /// Records the active [spec] and [tier] (or `null` [spec] when Cover Wall is
  /// active) and updates the shader error from [renderer].
  void syncActiveScene(
    ShaderGraphRenderer renderer, {
    required SceneSpec? spec,
    required VisualizerTier tier,
  }) {
    _activeSpec = spec;
    _activeTier = tier;
    setShaderError(
      spec == null ? null : renderer.sceneError(spec, tier: tier),
    );
  }

  /// Refreshes the shader error from [renderer] for the currently active scene
  /// and tier, leaving the shader error cleared when no scene is active.
  void handleShaderError(ShaderGraphRenderer renderer) {
    final spec = _activeSpec;
    setShaderError(
      spec == null ? null : renderer.sceneError(spec, tier: _activeTier),
    );
  }

  void _sync() {
    final String? error;
    if (_engineError != null &&
        _shaderError != null &&
        _engineError != _shaderError) {
      error = '$_engineError\n$_shaderError';
    } else {
      error = _engineError ?? _shaderError;
    }
    controller.problem.value = error;
    if (error != null) controller.stopWaiting();
  }
}

/// The visualizer surface, executing declarative GLSL scene graphs via
/// Flutter's [FragmentProgram] pipeline inside the active [VisualizerTier].
class VisualizerSurface extends StatefulWidget {
  final VisualizerController controller;

  /// Optional test hook overriding shader asset loading on the internal
  /// [ShaderGraphRenderer].
  @visibleForTesting
  final Future<ui.FragmentProgram> Function(String assetPath)? debugLoadProgram;

  /// Optional test hook overriding the incoming visualizer frame stream.
  @visibleForTesting
  final Stream<RustSignalPack<VisualizerFrameSignal>>? debugFrameStream;

  /// Optional test hook overriding the visibility coordinator.
  @visibleForTesting
  final VisualizerVisibilityCoordinator? debugVisibilityCoordinator;

  /// Optional test hook intercepting outbound Rust requests without FFI.
  @visibleForTesting
  final void Function(Object request)? debugSendSignal;

  /// Optional test hook overriding the background shader warmup progress stream
  /// shown by [VisualizerLoadingIndicator] while awaiting the first frame.
  @visibleForTesting
  final ValueListenable<ShaderWarmupProgress>? debugWarmupProgress;

  /// Optional test hook enabling or disabling the Windows scene-ready warmup
  /// gate deterministically regardless of host OS.
  @visibleForTesting
  final bool? debugUseWindowsWarmupGate;

  /// Optional test hook injecting a [WindowsShaderWarmupProcess] coordinator.
  @visibleForTesting
  final WindowsShaderWarmupProcess? debugWarmupProcess;

  /// Optional test hook overriding disk warmup state checks for a scene.
  @visibleForTesting
  final Future<bool> Function(SceneSpec spec, VisualizerTier tier)?
  debugAreSceneAssetsWarmed;

  /// Optional test hook overriding [executableBuildSignature].
  @visibleForTesting
  final String? debugBuildSignature;

  /// The surfaces mounted right now. The visualizer engine has one PCM tap: a
  /// surface starts and stops it, and the desktop assistant's groove starts it only
  /// while none is mounted (see `AssistantGroove`).
  static int active = 0;

  const VisualizerSurface({
    super.key,
    required this.controller,
    @visibleForTesting this.debugLoadProgram,
    @visibleForTesting this.debugFrameStream,
    @visibleForTesting this.debugVisibilityCoordinator,
    @visibleForTesting this.debugSendSignal,
    @visibleForTesting this.debugWarmupProgress,
    @visibleForTesting this.debugUseWindowsWarmupGate,
    @visibleForTesting this.debugWarmupProcess,
    @visibleForTesting this.debugAreSceneAssetsWarmed,
    @visibleForTesting this.debugBuildSignature,
  });

  @override
  State<VisualizerSurface> createState() => _VisualizerSurfaceState();
}

class _VisualizerSurfaceState extends State<VisualizerSurface>
    with WidgetsBindingObserver, SingleTickerProviderStateMixin {
  late final VisualizerScenesProvider _scenes;
  late final VisualizerTierProvider _tierProvider;
  late final VisualizerVisibilityCoordinator _visibility;
  late final ShaderGraphRenderer _renderer;
  late final Ticker _ticker;
  final _sleep = TierTickerSleep();

  StreamSubscription<dynamic>? _frameSub;
  StreamSubscription<dynamic>? _coversSub;
  VisualizerFrameSignal? _latestFrame;
  Uint8List? _latestSurfaceBytes;

  Size _viewportSize = Size.zero;
  double _pixelRatio = 1.0;
  bool _started = false;
  bool _disposed = false;
  int? _accent;
  bool? _visible;
  int _sentWidth = 0;
  int _sentHeight = 0;
  double _sentQuality = -1;
  VisualizerTier? _sentTier;
  String? _sentSceneId;
  String? _preparedSceneId;
  String? _preparedScenePath;
  late final VisualizerProblemCoordinator _problems;
  // Number of frames rendered for the prepared scene this run. Reset on a scene
  // switch; the startup hang guard clears its pending marker once this reaches
  // [_stableFramesBeforeClearingPending].
  int _stableFrameCount = 0;
  bool _sceneRendered = false;
  Timer? _statusTimer;
  final ValueNotifier<bool> _hasFrame = ValueNotifier(false);
  final ValueNotifier<bool> _sceneGateWaiting = ValueNotifier(false);
  String? _gatedSceneId;
  int _sceneGateGeneration = 0;

  VisualizerController get _controller => widget.controller;
  bool get _isUsingNativeGl =>
      _isNativeGlEnabled() &&
      _latestFrame?.isCoverWall != true &&
      _nativeGlSceneId(_preparedSceneId) != null;
  bool get _useWindowsWarmupGate =>
      widget.debugUseWindowsWarmupGate ?? Platform.isWindows;
  WindowsShaderWarmupProcess get _warmupProcess =>
      widget.debugWarmupProcess ?? WindowsShaderWarmupProcess.instance;

  @override
  void initState() {
    super.initState();
    VisualizerSurface.active += 1;
    _scenes = context.read<VisualizerScenesProvider>();
    _tierProvider = context.read<VisualizerTierProvider>();
    _visibility =
        widget.debugVisibilityCoordinator ?? VisualizerVisibilityCoordinator();
    _problems = VisualizerProblemCoordinator(_controller);
    _controller.attach(resumesScene: _scenes.resumesScene);

    _renderer = ShaderGraphRenderer(
      onFrameReady: (aspect) {
        if (_disposed) return;
        _controller.textureAspect.value = aspect;
        _controller.frameTick.value = _controller.frameTick.value + 1;
        _stableFrameCount += 1;
        if (!_sceneRendered &&
            _stableFrameCount >= _stableFramesBeforeClearingPending) {
          _sceneRendered = true;
          final renderedPath = _preparedScenePath ?? _controller.scenePath.value;
          if (renderedPath != null) _scenes.markSceneRendered(renderedPath);
        }
        if (!_hasFrame.value) {
          _hasFrame.value = true;
        }
      },
      onPerfStats: (stats) {
        if (_disposed) return;
        _tierProvider.updatePerfStats(stats);
      },
      onShaderError: (_, _) {
        if (_disposed) return;
        _problems.handleShaderError(_renderer);
      },
      loadProgram: widget.debugLoadProgram,
    );
    _controller.livePainter = _renderer.paintComposite;

    _ticker = createTicker(_onTick);
    final frameStream =
        widget.debugFrameStream ?? VisualizerFrameSignal.rustSignalStream;
    _frameSub = frameStream.listen((signal) {
      if (_disposed) return;
      if (signal.message.isCoverWall) {
        _clearToCoverWall();
        return;
      }
      _latestFrame = signal.message;
      _latestSurfaceBytes = signal.binary.isNotEmpty ? signal.binary : null;
      final spec = SceneRegistry.byName(signal.message.sceneName);
      if (_preparedSceneId != spec.id) {
        final prevNativeScene = _isNativeGlEnabled()
            ? _nativeGlSceneId(_preparedSceneId)
            : null;
        _preparedSceneId = spec.id;
        final nextNativeScene = _isNativeGlEnabled()
            ? _nativeGlSceneId(_preparedSceneId)
            : null;
        final usingNativeGl = nextNativeScene != null;
        final scenePath = 'builtin:${spec.displayName}';
        _preparedScenePath = scenePath;
        _stableFrameCount = 0;
        _sceneRendered = false;
        _problems.syncActiveScene(
          _renderer,
          spec: usingNativeGl ? null : spec,
          tier: _tierProvider.effectiveTier,
        );
        _scenes.markScenePending(scenePath);
        if (usingNativeGl) {
          _sleep.cancel();
          if (_ticker.isActive) {
            _ticker.stop();
          }
        } else {
          unawaited(
            _prepareSceneWhenReady(spec, tier: _tierProvider.effectiveTier),
          );
          if (_started && !_ticker.isActive && !_disposed) {
            unawaited(_ticker.start());
          }
        }
        if (prevNativeScene != nextNativeScene && mounted) {
          setState(() {});
        }
        // The viewport resolution depends on the scene (physical for Pixel
        // City, tier-scaled otherwise), so re-send it on a scene switch even
        // when the window size has not changed.
        if (_viewportSize.width >= 2 && _viewportSize.height >= 2) {
          _syncViewport(
            _viewportSize,
            _pixelRatio,
            _tierProvider.effectiveTier,
          );
        }
      }
      if (!_isUsingNativeGl &&
          _visible == true &&
          _viewportSize.width >= 2 &&
          _viewportSize.height >= 2) {
        _renderer.prefetchFrame(
          spec: spec,
          frame: signal.message,
          surfaceBytes: _latestSurfaceBytes,
          size: _viewportSize,
          devicePixelRatio: _pixelRatio,
          profile: TierProfile.forTier(_tierProvider.effectiveTier),
        );
      }
    });
    _coversSub = VisualizerCoversSignal.rustSignalStream.listen((signal) {
      if (_disposed) return;
      _renderer.updateCovers(signal.message);
    });

    scheduleMicrotask(() {
      if (!_disposed) _scenes.sceneShowing = _controller.waiting.value;
    });

    WidgetsBinding.instance.addObserver(this);
    final windowVisible = _isLifecycleVisible(
      WidgetsBinding.instance.lifecycleState,
    );
    _visible = windowVisible;
    _visibility.registerSurface(windowVisible: windowVisible);
    if (widget.debugSendSignal == null) {
      _statusTimer = Timer.periodic(
        const Duration(milliseconds: 250),
        (_) => _pollStatus(),
      );
    }
  }

  void _clearToCoverWall() {
    final wasUsingNativeGl = _isUsingNativeGl;
    _sceneGateGeneration += 1;
    _gatedSceneId = null;
    _sceneGateWaiting.value = false;
    _latestFrame = null;
    _latestSurfaceBytes = null;
    _preparedSceneId = null;
    _preparedScenePath = null;
    _stableFrameCount = 0;
    _sceneRendered = false;
    _problems.syncActiveScene(
      _renderer,
      spec: null,
      tier: _tierProvider.effectiveTier,
    );
    _renderer.clearVisualState();
    final changed =
        wasUsingNativeGl ||
        _hasFrame.value ||
        _controller.previewImage.value != null ||
        _controller.frameTick.value != 0;
    _hasFrame.value = false;
    _controller.previewImage.value = null;
    _controller.frameTick.value = 0;
    if (changed && mounted) {
      setState(() {});
    }
  }

  void _onTick(Duration elapsed) {
    if (_disposed || !mounted) return;
    if (_visible == false) return;
    if (_isUsingNativeGl) return;
    final frame = _latestFrame;
    if (frame == null) return;

    if (frame.isCoverWall) {
      _clearToCoverWall();
      return;
    }

    if (_viewportSize.width < 2 || _viewportSize.height < 2) return;
    if (_sceneGateWaiting.value) return;
    final spec = SceneRegistry.byName(frame.sceneName);
    final profile = _tierProvider.profile;
    _problems.syncActiveScene(_renderer, spec: spec, tier: profile.tier);
    final frameTime = SchedulerBinding.instance.currentFrameTimeStamp;
    _renderer.renderFrame(
      spec: spec,
      frame: frame,
      surfaceBytes: _latestSurfaceBytes,
      size: _viewportSize,
      devicePixelRatio: _pixelRatio,
      profile: profile,
      frameTime: frameTime,
    );
    // The renderer draws on TierFramePace.shared's frames; between them the
    // ticker sleeps, on T0 and T1, which draw on fewer frames than refreshes.
    if (profile.tier.number <= 1) {
      _sleep.untilDue(
        _ticker,
        TierFramePace.shared,
        profile.targetFps,
        screenRefreshRate(context),
      );
    }
  }

  void _syncAccent(Color accent) {
    final argb = accent.hexValue;
    if (_accent == argb) return;
    _accent = argb;
    final request = SetVisualizerAccentRequest(argb: argb);
    if (widget.debugSendSignal != null) {
      widget.debugSendSignal!(request);
    } else {
      request.sendSignalToRust();
    }
  }

  void _syncViewport(Size size, double pixelRatio, VisualizerTier tier) {
    // A CPU-rasterized pixel-art scene (City Craft) rasterizes for the true
    // physical canvas so its art scales by whole physical pixels; every other
    // scene keeps the tier's render-scale budget.
    final spec = SceneRegistry.byName(_latestFrame?.sceneName ?? '');
    final (width, height) = spec.rendersAtPhysicalSize
        ? visualizerPhysicalSize(size, pixelRatio)
        : TierProfile.forTier(tier).resolveRenderSize(size, pixelRatio);
    final quality = tier.frameQuality;
    if (_sentWidth == width &&
        _sentHeight == height &&
        _sentQuality == quality &&
        _sentTier == tier &&
        _sentSceneId == spec.id) {
      return;
    }
    _sentWidth = width;
    _sentHeight = height;
    _sentQuality = quality;
    _sentTier = tier;
    _sentSceneId = spec.id;
    final request = SetVisualizerViewportRequest(
      width: width,
      height: height,
      quality: quality,
      tier: tier.wireTier,
    );
    if (widget.debugSendSignal != null) {
      widget.debugSendSignal!(request);
    } else {
      request.sendSignalToRust();
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) =>
      _syncVisible(state);

  static bool _isLifecycleVisible(AppLifecycleState? state) => switch (state) {
    AppLifecycleState.hidden ||
    AppLifecycleState.paused ||
    AppLifecycleState.detached =>
      false,
    _ => true,
  };

  void _syncVisible(AppLifecycleState? state) {
    final visible = _isLifecycleVisible(state);
    if (_visible == visible) return;
    _visible = visible;
    _visibility.setMainWindowVisibility(visible);
  }

  @override
  void dispose() {
    _disposed = true;
    VisualizerSurface.active -= 1;
    _visibility.unregisterSurface();
    WidgetsBinding.instance.removeObserver(this);
    _sleep.cancel();
    _ticker.stop();
    _ticker.dispose();
    _statusTimer?.cancel();
    _frameSub?.cancel();
    _coversSub?.cancel();
    _controller.detach();
    _sceneGateGeneration += 1;
    _hasFrame.dispose();
    _sceneGateWaiting.dispose();

    final controller = _controller;
    final renderer = _renderer;
    final tierProvider = _tierProvider;
    final scenes = _scenes;
    scheduleMicrotask(() {
      controller.previewImage.value = null;
      scenes.sceneShowing = false;
      tierProvider.updatePerfStats(null);
      renderer.dispose();
    });

    if (_started) {
      final request = StopVisualizerRequest();
      if (widget.debugSendSignal != null) {
        widget.debugSendSignal!(request);
      } else {
        request.sendSignalToRust();
      }
    }
    super.dispose();
  }

  Future<void> _start() async {
    if (_started || _disposed) return;
    _started = true;

    try {
      if (widget.debugSendSignal == null) {
        await _scenes.refresh();
      }
      if (_disposed) return;
      final defaultScene = SceneRegistry.defaultScene;
      final defaultUsesNativeGl =
          _isNativeGlEnabled() && _nativeGlSceneId(defaultScene.id) != null;
      _problems.syncActiveScene(
        _renderer,
        spec: defaultUsesNativeGl ? null : defaultScene,
        tier: _tierProvider.effectiveTier,
      );
      if (!defaultUsesNativeGl) {
        unawaited(
          _prepareSceneWhenReady(
            defaultScene,
            tier: _tierProvider.effectiveTier,
          ),
        );
      }
      final request = StartVisualizerRequest(fps: _engineTickFps);
      if (widget.debugSendSignal != null) {
        widget.debugSendSignal!(request);
      } else {
        request.sendSignalToRust();
      }
      if (!_isUsingNativeGl && !_ticker.isActive && !_disposed) {
        unawaited(_ticker.start());
      }
    } catch (e) {
      error$('Failed to start the visualizer: $e');
      _problems.setEngineError(e.toString());
    }
  }

  /// On Windows, avoids calling [ShaderGraphRenderer.prepareScene] on the main
  /// Raster thread while the target scene's shaders are not yet cached in
  /// `dxbc_cache`. Instead, prioritizes those shaders in the background worker
  /// queue and holds [VisualizerLoadingIndicator] until they complete.
  /// Non-Windows platforms bypass this gate completely.
  Future<void> _prepareSceneWhenReady(
    SceneSpec spec, {
    required VisualizerTier tier,
  }) async {
    if (!_useWindowsWarmupGate) {
      _sceneGateGeneration += 1;
      _gatedSceneId = null;
      _sceneGateWaiting.value = false;
      unawaited(_renderer.prepareScene(spec, tier: tier));
      return;
    }
    if (_gatedSceneId == spec.id && _sceneGateWaiting.value) {
      return;
    }

    final generation = ++_sceneGateGeneration;
    final warmup = _warmupProcess;
    final requiredAssets = VisualizerShaderWarmup.requiredAssetsForScene(
      spec,
      tier: tier,
    );
    final buildSignature =
        widget.debugBuildSignature ?? executableBuildSignature();
    final expectedSignature = VisualizerShaderWarmup.signatureFor(
      buildSignature,
      tier,
    );

    if (warmup.activeSignature == expectedSignature &&
        warmup.areAssetsReady(requiredAssets)) {
      _gatedSceneId = null;
      _sceneGateWaiting.value = false;
      unawaited(_renderer.prepareScene(spec, tier: tier));
      return;
    }

    _gatedSceneId = spec.id;
    _sceneGateWaiting.value = true;

    final alreadyWarmedOnDisk = widget.debugAreSceneAssetsWarmed != null
        ? await widget.debugAreSceneAssetsWarmed!(spec, tier)
        : await VisualizerShaderWarmup.areAssetsWarmedFor(
            assets: requiredAssets,
            tier: tier,
            buildSignature: buildSignature,
          );
    if (_disposed || generation != _sceneGateGeneration) return;
    if (alreadyWarmedOnDisk) {
      _gatedSceneId = null;
      _sceneGateWaiting.value = false;
      unawaited(_renderer.prepareScene(spec, tier: tier));
      return;
    }

    await warmup.start(
      tier: tier,
      disabledScenePaths: _scenes.disabledScenePaths,
      buildSignature: buildSignature,
    );
    if (_disposed || generation != _sceneGateGeneration) return;

    if (!warmup.areAssetsReady(requiredAssets)) {
      warmup.prioritizeAssets(requiredAssets);
      await warmup.waitForAssets(requiredAssets);
    }
    if (_disposed || generation != _sceneGateGeneration) return;

    _gatedSceneId = null;
    _sceneGateWaiting.value = false;
    unawaited(_renderer.prepareScene(spec, tier: tier));
  }

  void _updateLabel(VisualizerStatusResponse status) {
    _problems.setEngineError(status.lastError);
  }

  Future<void> _pollStatus() async {
    if (!_started || _disposed) return;

    try {
      final signal = await awaitResponse(
        'VisualizerStatusRequest',
        VisualizerStatusResponse.rustSignalStream,
        timeout: const Duration(seconds: 1),
        responseCallId: (response) => response.message.callId?.toInt(),
        send: (callId) =>
            VisualizerStatusRequest(callId: callId).sendSignalToRust(),
      );
      if (_disposed || !mounted) return;
      final status = signal.message;

      _scenes.setInputs(status.inputs);
      _updateLabel(status);
      final path = visualizerScenePath(status);
      _controller.scenePath.value = path.isEmpty ? null : path;
      _controller.sceneName.value = path.isEmpty ? null : status.presetName;
      if (path.isNotEmpty) {
        _scenes.setLastScene(path);
        if (_sceneRendered) _scenes.markSceneRendered(path);
        _controller.stopWaiting();
      }
      _scenes.sceneShowing = path.isEmpty
          ? _controller.waiting.value
          : path != kCoverWallScenePath;
      if (path == kCoverWallScenePath) {
        _clearToCoverWall();
      }
    } on TimeoutException {
      // Next tick polls again.
    } on RequestFailure catch (failure) {
      error$('Could not read visualizer status: ${failure.detail}');
    }
  }

  @override
  Widget build(BuildContext context) {
    final pixelRatio = MediaQuery.devicePixelRatioOf(context);
    final tier = context.watch<VisualizerTierProvider>().effectiveTier;
    _syncAccent(FluentTheme.of(context).accentColor);

    return LayoutBuilder(
      builder: (context, constraints) {
        final size = constraints.biggest;
        if (size.width > 0 && size.height > 0 && size.isFinite) {
          _viewportSize = size;
          _pixelRatio = pixelRatio;
          _syncViewport(size, pixelRatio, tier);
          if (!_started) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (!mounted || _disposed) return;
              _start();
            });
          }
        }

        return _buildOutput();
      },
    );
  }

  Widget _buildOutput() {
    if (_latestFrame?.isCoverWall == true) {
      return const SizedBox.expand();
    }
    if (_isNativeGlEnabled()) {
      final nativeScene = _nativeGlSceneId(_preparedSceneId);
      if (nativeScene != null) {
        return ColoredBox(
          key: const ValueKey('visualizer_native_gl'),
          color: Colors.black,
          child: RuneGlTextureView(
            sceneId: nativeScene,
            active: _visible != false,
          ),
        );
      }
    }
    return ListenableBuilder(
      listenable: Listenable.merge([
        _hasFrame,
        _sceneGateWaiting,
        _controller.scenePath,
        _controller.problem,
      ]),
      builder: (context, _) {
        final showLoading =
            (!_hasFrame.value || _sceneGateWaiting.value) &&
            _controller.scenePath.value != kCoverWallScenePath &&
            _controller.problem.value == null;
        final Widget content = _hasFrame.value
            ? ColoredBox(
                key: const ValueKey('visualizer_frame'),
                color: Colors.black,
                child: Center(
                  child: ValueListenableBuilder<double>(
                    valueListenable: _controller.textureAspect,
                    builder: (context, aspect, paintChild) {
                      return AspectRatio(
                        aspectRatio: aspect > 0 ? aspect : 16 / 9,
                        child: paintChild,
                      );
                    },
                    child: CustomPaint(
                      painter: VisualizerCanvasPainter(controller: _controller),
                      size: Size.infinite,
                    ),
                  ),
                ),
              )
            : const SizedBox.expand(key: ValueKey('visualizer_empty'));

        return Stack(
          fit: StackFit.expand,
          children: [
            content,
            VisualizerLoadingOverlay(
              visible: showLoading,
              progress: widget.debugWarmupProgress ?? _warmupProcess.progress,
            ),
          ],
        );
      },
    );
  }
}

/// Paints the active visualizer frame directly onto Flutter's [Canvas].
class VisualizerCanvasPainter extends CustomPainter {
  VisualizerCanvasPainter({
    required this.controller,
    this.preview = false,
  }) : super(repaint: controller.frameTick);

  final VisualizerController controller;
  final bool preview;

  @override
  void paint(Canvas canvas, Size size) {
    controller.livePainter?.call(canvas, size, preview: preview);
  }

  @override
  bool shouldRepaint(covariant VisualizerCanvasPainter oldDelegate) =>
      oldDelegate.controller != controller || oldDelegate.preview != preview;
}

@visibleForTesting
String visualizerScenePath(VisualizerStatusResponse status) {
  switch (status.runtime) {
    case VisualizerRuntimeStatusRunning():
      return status.presetPath;
    case VisualizerRuntimeStatusStopped():
    case VisualizerRuntimeStatusNotRunningYet():
      return '';
  }
  throw StateError('Unknown visualizer runtime status');
}
