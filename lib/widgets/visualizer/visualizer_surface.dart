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
import '../../providers/library_open_state.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/visualizer_tier.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/color_brightness.dart';
import '../../utils/rune_log.dart';
import '../playback_controller/fft_visualize.dart';
import 'engine/pixel_surface_renderer.dart';
import 'engine/scene_spec.dart';
import 'engine/scenes/scene_registry.dart';
import 'engine/tier_frame_pace.dart';
import 'visualizer_controller.dart';
import 'visualizer_loading_indicator.dart';
import 'visualizer_render_size.dart';
import 'visualizer_warmup_overlay.dart';

const int _engineTickFps = 60;

bool _supportsNativeGlPlatform() =>
    Platform.isLinux ||
    Platform.isWindows ||
    Platform.isMacOS ||
    Platform.isIOS ||
    Platform.isAndroid;

const Set<String> _kSupportedNativeGlScenes = {
  'armillary',
  'bellamy',
  'crt_wall',
  'emoji_tunnel',
  'growth',
  'meadow',
  'neon_street',
  'paperclip',
  'torii_sea',
  'validation',
};

/// Resolves the native GL scene id for [sceneId], or `null` when [sceneId]
/// uses the CPU pixel-art surface path (or is not a native GL scene).
@visibleForTesting
String? resolveNativeGlSceneId(String? sceneId) {
  if (!_supportsNativeGlPlatform()) return null;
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
/// recovery pending marker for a CPU pixel-art scene.
const int _stableFramesBeforeClearingPending = 20;

/// Number of completed native GL frames required before clearing the startup
/// crash recovery pending marker for a GPU scene.
const int _stableNativeFrames = 5;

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

/// Reconciles engine status errors and CPU-surface shader load failures onto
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

  /// Clears any active CPU or native GL shader error.
  void clearShaderError() => setShaderError(null);

  /// Records the active [spec] (or `null` when Cover Wall or a native GL scene
  /// is active) and updates the shader error from [renderer].
  void syncActiveScene(
    PixelSurfaceRenderer renderer, {
    required SceneSpec? spec,
  }) {
    _activeSpec = spec;
    setShaderError(spec == null ? null : renderer.sceneError(spec));
  }

  /// Refreshes the shader error from [renderer] for the currently active CPU
  /// scene, leaving the shader error cleared when no CPU scene is active.
  void handleShaderError(PixelSurfaceRenderer renderer) {
    final spec = _activeSpec;
    setShaderError(spec == null ? null : renderer.sceneError(spec));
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

/// The visualizer surface: renders all 9 GPU scenes via the native
/// `visualizer-gl` (`RuneGlTextureView`) backend by default across Linux,
/// Windows, macOS, iOS, and Android, and renders the 3 CPU pixel-art scenes
/// (`aquarium`, `city_craft`, `endless_subway`) via [PixelSurfaceRenderer].
class VisualizerSurface extends StatefulWidget {
  final VisualizerController controller;

  /// Optional test hook overriding shader asset loading on the internal
  /// [PixelSurfaceRenderer].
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

  /// Optional test hook overriding the registry of the spectrum's consumers.
  @visibleForTesting
  final FFTVisualizerRegistry? debugFftRegistry;

  /// The surfaces mounted right now. The visualizer engine has one PCM tap: a
  /// surface starts and stops it, and the desktop assistant's groove starts it
  /// only while none is mounted (see `AssistantGroove`).
  static int active = 0;

  const VisualizerSurface({
    super.key,
    required this.controller,
    @visibleForTesting this.debugLoadProgram,
    @visibleForTesting this.debugFrameStream,
    @visibleForTesting this.debugVisibilityCoordinator,
    @visibleForTesting this.debugSendSignal,
    @visibleForTesting this.debugFftRegistry,
  });

  @override
  State<VisualizerSurface> createState() => _VisualizerSurfaceState();
}

class _VisualizerSurfaceState extends State<VisualizerSurface>
    with WidgetsBindingObserver, SingleTickerProviderStateMixin {
  late final VisualizerScenesProvider _scenes;
  late final VisualizerTierProvider _tierProvider;
  late final VisualizerVisibilityCoordinator _visibility;
  late final FFTVisualizerRegistry _fft;
  late final PixelSurfaceRenderer _renderer;
  late final Ticker _ticker;
  final _sleep = TierTickerSleep();

  StreamSubscription<dynamic>? _frameSub;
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
  // Number of frames rendered for the prepared CPU scene this run. Reset on a
  // scene switch; the startup hang guard clears its pending marker once this
  // reaches [_stableFramesBeforeClearingPending].
  int _stableFrameCount = 0;
  bool _sceneRendered = false;
  Timer? _statusTimer;
  final ValueNotifier<bool> _hasFrame = ValueNotifier(false);
  RuneGlWarmupProgress? _warmupProgress;
  // Whether the native texture has the prepared scene, and whether a frame of
  // it was presented since. A frame that was on its way when the scene
  // changed is one of the scene before.
  bool _nativeSceneReady = false;
  final ValueNotifier<bool> _hasNativeFrame = ValueNotifier(false);
  // The open library, which tells whether the app controls another device.
  // None in a tree without one.
  LibraryOpenStateProvider? _library;
  bool _consumesSpectrum = false;

  VisualizerController get _controller => widget.controller;
  bool get _isUsingNativeGl =>
      _latestFrame?.isCoverWall != true &&
      resolveNativeGlSceneId(_preparedSceneId) != null;

  @override
  void initState() {
    super.initState();
    VisualizerSurface.active += 1;
    _scenes = context.read<VisualizerScenesProvider>();
    _tierProvider = context.read<VisualizerTierProvider>();
    _visibility =
        widget.debugVisibilityCoordinator ?? VisualizerVisibilityCoordinator();
    _problems = VisualizerProblemCoordinator(_controller);
    _fft = widget.debugFftRegistry ?? FFTVisualizerRegistry();
    _library = Provider.of<LibraryOpenStateProvider?>(context, listen: false);
    _library?.addListener(_syncSpectrumConsumer);
    _syncSpectrumConsumer();
    _controller.attach(resumesScene: _scenes.resumesScene);

    _renderer = PixelSurfaceRenderer(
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
    _controller.livePainter = _renderer.paint;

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
        final prevNativeScene = resolveNativeGlSceneId(_preparedSceneId);
        _preparedSceneId = spec.id;
        final nextNativeScene = resolveNativeGlSceneId(_preparedSceneId);
        final usingNativeGl = nextNativeScene != null;
        final scenePath = 'builtin:${spec.displayName}';
        _preparedScenePath = scenePath;
        _stableFrameCount = 0;
        _sceneRendered = false;
        _problems.syncActiveScene(
          _renderer,
          spec: usingNativeGl ? null : spec,
        );
        _scenes.markScenePending(scenePath);
        if (usingNativeGl) {
          _sleep.cancel();
          if (_ticker.isActive) {
            _ticker.stop();
          }
          _renderer.clearVisualState();
          _hasFrame.value = false;
          // The texture reports the scene ready again only when it is given
          // another one.
          if (prevNativeScene != nextNativeScene) _forgetNativeFrame();
        } else {
          _warmupProgress = null;
          _forgetNativeFrame();
          if (!_controller.isDisposed) {
            _controller.nativeTextureId.value = null;
          }
          unawaited(_renderer.prepareScene(spec));
          if (_started &&
              _visible != false &&
              !_ticker.isActive &&
              !_disposed) {
            unawaited(_ticker.start());
          }
        }
        if (prevNativeScene != nextNativeScene && mounted) {
          setState(() {});
        }
        // The viewport resolution depends on the scene (physical for CPU
        // pixel-art scenes, tier-scaled otherwise), so re-send it on a scene
        // switch even when the window size has not changed.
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

  /// While the app controls another device, the scenes draw from the
  /// spectrum that device computes for the bars of the playback controller,
  /// and it stops computing when told the last consumer is gone: the surface
  /// is one then, with or without the bars. What plays on this device is
  /// drawn from its PCM tap, and asks for no spectrum.
  void _syncSpectrumConsumer() {
    final consumes = _library?.isRemoteControl ?? false;
    if (consumes == _consumesSpectrum) return;
    _consumesSpectrum = consumes;
    if (consumes) {
      _fft.register(this);
    } else {
      _fft.unregister(this);
    }
  }

  void _forgetNativeFrame() {
    _nativeSceneReady = false;
    _hasNativeFrame.value = false;
  }

  void _clearToCoverWall() {
    final wasUsingNativeGl = _isUsingNativeGl;
    _latestFrame = null;
    _latestSurfaceBytes = null;
    _preparedSceneId = null;
    _preparedScenePath = null;
    _stableFrameCount = 0;
    _sceneRendered = false;
    _warmupProgress = null;
    _forgetNativeFrame();
    _sleep.cancel();
    if (_ticker.isActive) {
      _ticker.stop();
    }
    _problems.syncActiveScene(_renderer, spec: null);
    _renderer.clearVisualState();
    final changed =
        wasUsingNativeGl ||
        _hasFrame.value ||
        _controller.nativeTextureId.value != null ||
        _controller.previewImage.value != null ||
        _controller.frameTick.value != 0;
    _hasFrame.value = false;
    if (!_controller.isDisposed) {
      _controller.nativeTextureId.value = null;
      _controller.previewImage.value = null;
      _controller.frameTick.value = 0;
    }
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
    final spec = SceneRegistry.byName(frame.sceneName);
    if (!spec.isCpuSurface) return;
    final profile = _tierProvider.profile;
    _problems.syncActiveScene(_renderer, spec: spec);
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

  (int, int)? _resolveNativeRenderSize(
    SceneSpec spec,
    Size size,
    double pixelRatio,
    TierProfile profile,
  ) {
    if (size.width < 2 || size.height < 2 || !size.isFinite) return null;
    if (spec.pixelArt) {
      // Paperclip uses `scaleOfScreen: true`: cap at 1920x1080 without tier
      // downscaling so its 0.25x passes keep sharp 4-pixel-wide art cells.
      return visualizerRenderSize(size, pixelRatio);
    }
    return profile.resolveRenderSize(size, pixelRatio);
  }

  void _syncViewport(Size size, double pixelRatio, VisualizerTier tier) {
    // CPU-rasterized pixel-art scenes rasterize for the true physical canvas
    // so their art scales by whole physical pixels; Paperclip uses the
    // 1920x1080-capped screen render size (`scaleOfScreen: true`); all other
    // GPU scenes keep the tier's render-scale budget.
    final spec = SceneRegistry.byName(
      _preparedSceneId ?? _latestFrame?.sceneName ?? '',
    );
    final (width, height) = spec.rendersAtPhysicalSize
        ? visualizerPhysicalSize(size, pixelRatio)
        : spec.pixelArt
        ? visualizerRenderSize(size, pixelRatio)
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
    if (!visible) {
      _sleep.cancel();
      if (_ticker.isActive) {
        _ticker.stop();
      }
    } else if (_started &&
        !_disposed &&
        !_isUsingNativeGl &&
        _preparedSceneId != null &&
        !_ticker.isActive) {
      unawaited(_ticker.start());
    }
    if (mounted) {
      setState(() {});
    }
  }

  @override
  void dispose() {
    _disposed = true;
    VisualizerSurface.active -= 1;
    _visibility.unregisterSurface();
    _library?.removeListener(_syncSpectrumConsumer);
    if (_consumesSpectrum) _fft.unregister(this);
    WidgetsBinding.instance.removeObserver(this);
    _sleep.cancel();
    _ticker.stop();
    _ticker.dispose();
    _statusTimer?.cancel();
    _frameSub?.cancel();
    _controller.detach();
    _hasFrame.dispose();
    _hasNativeFrame.dispose();

    final controller = _controller;
    final renderer = _renderer;
    final tierProvider = _tierProvider;
    final scenes = _scenes;
    scheduleMicrotask(() {
      if (!controller.isDisposed) {
        controller.previewImage.value = null;
        controller.nativeTextureId.value = null;
      }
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
      final defaultUsesNativeGl = resolveNativeGlSceneId(defaultScene.id) != null;
      _problems.syncActiveScene(
        _renderer,
        spec: defaultUsesNativeGl ? null : defaultScene,
      );
      if (!defaultUsesNativeGl && defaultScene.isCpuSurface) {
        unawaited(_renderer.prepareScene(defaultScene));
      }
      final request = StartVisualizerRequest(fps: _engineTickFps);
      if (widget.debugSendSignal != null) {
        widget.debugSendSignal!(request);
      } else {
        request.sendSignalToRust();
      }
      if (_preparedSceneId != null &&
          !_isUsingNativeGl &&
          _visible != false &&
          !_ticker.isActive &&
          !_disposed) {
        unawaited(_ticker.start());
      }
    } catch (e) {
      error$('Failed to start the visualizer: $e');
      _problems.setEngineError(e.toString());
    }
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

  void _handleNativeGlReady() {
    if (_disposed) return;
    _nativeSceneReady = true;
    _problems.clearShaderError();
    _controller.stopWaiting();
  }

  void _handleNativeGlTextureIdChanged(int? id) {
    if (_disposed || _controller.isDisposed) return;
    _controller.nativeTextureId.value = id;
  }

  void _handleNativeGlFrameRendered() {
    if (_disposed || !_isUsingNativeGl) return;
    if (_nativeSceneReady) _hasNativeFrame.value = true;
    _stableFrameCount += 1;
    if (!_sceneRendered && _stableFrameCount >= _stableNativeFrames) {
      _sceneRendered = true;
      final renderedPath = _preparedScenePath ?? _controller.scenePath.value;
      if (renderedPath != null) {
        _scenes.markSceneRendered(renderedPath);
      }
    }
  }

  void _handleNativeGlError(Object error) {
    if (_disposed) return;
    warn$('Native GL visualizer unavailable for $_preparedSceneId: $error');
    _problems.setShaderError(error.toString());
  }

  void _handleNativeGlWarmupProgress(RuneGlWarmupProgress progress) {
    if (_disposed || !mounted) return;
    setState(() {
      _warmupProgress = progress;
    });
  }

  @override
  Widget build(BuildContext context) {
    final pixelRatio = MediaQuery.devicePixelRatioOf(context);
    final refreshRate = screenRefreshRate(context);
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

        return _buildOutput(tier, refreshRate);
      },
    );
  }

  Widget _buildOutput(VisualizerTier tier, double refreshRate) {
    if (_latestFrame?.isCoverWall == true) {
      return const SizedBox.expand();
    }
    final nativeScene = resolveNativeGlSceneId(_preparedSceneId);
    if (nativeScene != null) {
      final profile = TierProfile.forTier(tier);
      final spec = SceneRegistry.byName(nativeScene);
      final renderSize = _resolveNativeRenderSize(
        spec,
        _viewportSize,
        _pixelRatio,
        profile,
      );
      // T0 AB-frame offscreen time-slicing activates only for T0 scenes that
      // downscale into an offscreen FBO (continuous 3D scenes at 0.5x upscaled
      // via SceneCnn, and Paperclip at 0.25x). Tick at 60 Hz VSync so odd
      // ticks run Phase A (low-res render + glFlush, no present) and even
      // ticks run Phase B (upscale/post + present), yielding 30 presented fps.
      // Scenes that render at 1:1 (`meadow`, `validation`) never defer Phase A
      // and must stay on 30 fps `TierFramePace.shared`.
      final usesAbTimeSlicing = profile.usesAbTimeSlicingForScene(nativeScene);
      final warmup = _warmupProgress;
      final isWarmingUp = warmup != null && warmup.active && !warmup.isComplete;
      return ColoredBox(
        key: const ValueKey('visualizer_native_gl'),
        color: Colors.black,
        child: Stack(
          fit: StackFit.expand,
          children: [
            RuneGlTextureView(
              sceneId: nativeScene,
              active: _visible != false,
              targetWidth: renderSize?.$1,
              targetHeight: renderSize?.$2,
              filterQuality: spec.pixelArt
                  ? FilterQuality.none
                  : FilterQuality.low,
              shouldRenderFrame: !usesAbTimeSlicing && profile.targetFps < 60
                  ? (frameTime) =>
                        TierFramePace.shared.due(frameTime, profile.targetFps)
                  : null,
              sleepAfterTick: !usesAbTimeSlicing && profile.tier.number <= 1
                  ? () => TierFramePace.shared.sleep(
                      profile.targetFps,
                      refreshRate,
                    )
                  : null,
              onTextureReady: _handleNativeGlReady,
              onTextureIdChanged: _handleNativeGlTextureIdChanged,
              onFrameRendered: _handleNativeGlFrameRendered,
              onError: _handleNativeGlError,
              warmupOnFirstOpen: true,
              warmupTier: tier.number,
              onWarmupProgress: _handleNativeGlWarmupProgress,
            ),
            // Under the progress of the warm-up, which covers it: one of the
            // two is shown at a time.
            ListenableBuilder(
              listenable: Listenable.merge([
                _hasNativeFrame,
                _controller.problem,
              ]),
              builder: (context, _) => VisualizerLoadingOverlay(
                visible:
                    !_hasNativeFrame.value &&
                    !isWarmingUp &&
                    _controller.problem.value == null,
              ),
            ),
            VisualizerWarmupOverlay(progress: _warmupProgress),
          ],
        ),
      );
    }
    return ListenableBuilder(
      listenable: Listenable.merge([
        _hasFrame,
        _controller.scenePath,
        _controller.problem,
      ]),
      builder: (context, _) {
        final showLoading =
            !_hasFrame.value &&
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
            VisualizerLoadingOverlay(visible: showLoading),
          ],
        );
      },
    );
  }
}

/// Paints the active CPU-surface visualizer frame directly onto Flutter's
/// [Canvas].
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
