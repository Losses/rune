import 'dart:async';
import 'dart:math' show max, min;
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform, kIsWeb, visibleForTesting;
import 'package:flutter/services.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import '../../constants/configurations.dart';
import '../../utils/api/query_mix_tracks.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/load_and_resize_image.dart';
import '../../utils/nearest_power_of_two.dart';
import '../../utils/query_list.dart';
import '../../utils/rune_log.dart';
import '../../utils/settings_manager.dart';
import 'constants/max_random_grid_config_size.dart';
import 'cover_wall_background.dart';
import 'gradient_container.dart';
import 'utils/calculate_cover_wall_size.dart';
import 'utils/cover_wall_background_painter.dart';
import 'utils/generate_tiles_of_size.dart';

/// Native GL scene identifier registered in `visualizer-gl`.
const String kUnifiedCoverWallGlSceneId = 'cover_wall';

/// Maximum dimension of the rasterized static cover-wall mosaic uploaded to GL.
const int kMaxCoverWallMosaicDimension = 2048;

/// Grace period to retain a released [RuneGlTextureController] so a route
/// replacement (`/cover_wall` <-> `/lyrics`) claims the live EGL context and
/// uploaded cover mosaic without disposing and recreating them.
const Duration kCoverWallGlLeaseGraceDuration = Duration(milliseconds: 500);

/// Process-local lease holding at most one live `cover_wall` GL controller so
/// synchronous `$replace('/lyrics')` / `$replace('/cover_wall')` transitions
/// reuse the same `EGLContext`, window surface, and uploaded mosaic texture.
class _SharedCoverWallGlLease {
  _SharedCoverWallGlLease._();

  static RuneGlTextureController? controller;
  static int? textureId;
  static int physW = 0;
  static int physH = 0;
  static RuneGlCoverWallParams? lastParams;
  static bool? lastOverlayEnabled;
  static bool? lastPaused;
  static List<String>? coverPaths;
  static bool pathsLoaded = false;
  static String? lastMosaicKey;
  static double lastMosaicW = -1;
  static double lastMosaicH = -1;
  static double lastMosaicDpr = -1;
  static int lastMosaicSeed = -1;
  static int lastMosaicGap = -1;

  static bool owned = false;
  static Timer? releaseTimer;

  static bool get canClaim =>
      !owned &&
      controller != null &&
      !controller!.isDisposed &&
      textureId != null;

  static bool isCurrent(RuneGlTextureController? candidate) =>
      candidate != null && identical(controller, candidate);

  static void cancelReleaseTimer() {
    releaseTimer?.cancel();
    releaseTimer = null;
  }

  static void registerOwned({
    required RuneGlTextureController newController,
    required int newTextureId,
    required int newPhysW,
    required int newPhysH,
    required RuneGlCoverWallParams? params,
    required bool? overlayEnabled,
    required bool? paused,
  }) {
    // Only take the shared lease slot when no other mounted surface owns it.
    if (owned && controller != null && !identical(controller, newController)) {
      return;
    }
    cancelReleaseTimer();
    if (controller != null && !identical(controller, newController)) {
      final stale = controller!;
      if (!stale.isDisposed) {
        unawaited(stale.dispose().catchError((Object _) {}));
      }
    }
    controller = newController;
    textureId = newTextureId;
    physW = newPhysW;
    physH = newPhysH;
    lastParams = params;
    lastOverlayEnabled = overlayEnabled;
    lastPaused = paused;
    coverPaths = null;
    pathsLoaded = false;
    lastMosaicKey = null;
    lastMosaicW = -1;
    lastMosaicH = -1;
    lastMosaicDpr = -1;
    lastMosaicSeed = -1;
    lastMosaicGap = -1;
    owned = true;
  }

  static void syncSnapshot({
    required RuneGlTextureController owner,
    required int newPhysW,
    required int newPhysH,
    required RuneGlCoverWallParams? params,
    required bool? overlayEnabled,
    required bool? paused,
    required List<String>? paths,
    required bool newPathsLoaded,
    required String? mosaicKey,
    required double mosaicW,
    required double mosaicH,
    required double mosaicDpr,
    required int mosaicSeed,
    required int mosaicGap,
  }) {
    if (!identical(controller, owner)) return;
    physW = newPhysW;
    physH = newPhysH;
    lastParams = params;
    lastOverlayEnabled = overlayEnabled;
    lastPaused = paused;
    coverPaths = paths;
    pathsLoaded = newPathsLoaded;
    lastMosaicKey = mosaicKey;
    lastMosaicW = mosaicW;
    lastMosaicH = mosaicH;
    lastMosaicDpr = mosaicDpr;
    lastMosaicSeed = mosaicSeed;
    lastMosaicGap = mosaicGap;
  }

  static void release({
    required RuneGlTextureController owner,
    required int newPhysW,
    required int newPhysH,
    required RuneGlCoverWallParams? params,
    required bool? overlayEnabled,
    required bool? paused,
    required List<String>? paths,
    required bool newPathsLoaded,
    required String? mosaicKey,
    required double mosaicW,
    required double mosaicH,
    required double mosaicDpr,
    required int mosaicSeed,
    required int mosaicGap,
  }) {
    if (!identical(controller, owner)) {
      if (!owner.isDisposed) {
        unawaited(owner.dispose().catchError((Object _) {}));
      }
      return;
    }
    if (owner.isDisposed || textureId == null) {
      reset(disposeController: true);
      return;
    }
    syncSnapshot(
      owner: owner,
      newPhysW: newPhysW,
      newPhysH: newPhysH,
      params: params,
      overlayEnabled: overlayEnabled,
      paused: paused,
      paths: paths,
      newPathsLoaded: newPathsLoaded,
      mosaicKey: mosaicKey,
      mosaicW: mosaicW,
      mosaicH: mosaicH,
      mosaicDpr: mosaicDpr,
      mosaicSeed: mosaicSeed,
      mosaicGap: mosaicGap,
    );
    owned = false;
    cancelReleaseTimer();
    releaseTimer = Timer(kCoverWallGlLeaseGraceDuration, () {
      if (!owned) {
        reset(disposeController: true);
      }
    });
  }

  static void reset({bool disposeController = true}) {
    cancelReleaseTimer();
    final old = controller;
    controller = null;
    textureId = null;
    physW = 0;
    physH = 0;
    lastParams = null;
    lastOverlayEnabled = null;
    lastPaused = null;
    coverPaths = null;
    pathsLoaded = false;
    lastMosaicKey = null;
    lastMosaicW = -1;
    lastMosaicH = -1;
    lastMosaicDpr = -1;
    lastMosaicSeed = -1;
    lastMosaicGap = -1;
    owned = false;
    if (disposeController && old != null && !old.isDisposed) {
      unawaited(old.dispose().catchError((Object _) {}));
    }
  }
}

/// Returns whether unified native GL cover wall rendering is enabled by
/// default on the current platform.
bool get isUnifiedCoverWallGlSupportedByPlatform =>
    !kIsWeb && defaultTargetPlatform == TargetPlatform.android;

/// Immutable handle describing an active shared [RuneGlTextureController]
/// backing a [UnifiedCoverWallGlSurface].
@immutable
class UnifiedCoverWallGlHandle {
  const UnifiedCoverWallGlHandle({
    required this.controller,
    required this.textureId,
    required this.backdropKey,
  });

  final RuneGlTextureController controller;
  final int textureId;
  final GlobalKey backdropKey;
}

/// Exposes the active [UnifiedCoverWallGlHandle] to descendants (such as
/// `LyricsDisplay`) so they render into the same EGL context and texture.
class UnifiedCoverWallGlScope extends InheritedWidget {
  const UnifiedCoverWallGlScope({
    super.key,
    required this.handle,
    this.isInitializing = false,
    required super.child,
  });

  final UnifiedCoverWallGlHandle? handle;

  /// Whether the enclosing [UnifiedCoverWallGlSurface] is still initializing
  /// its shared GL controller. Descendants such as `LyricsDisplay` must wait
  /// rather than spawning a second standalone EGL context.
  final bool isInitializing;

  static UnifiedCoverWallGlScope? maybeScopeOf(BuildContext context) {
    return context
        .dependOnInheritedWidgetOfExactType<UnifiedCoverWallGlScope>();
  }

  static UnifiedCoverWallGlHandle? maybeOf(BuildContext context) {
    return maybeScopeOf(context)?.handle;
  }

  @override
  bool updateShouldNotify(covariant UnifiedCoverWallGlScope oldWidget) =>
      oldWidget.handle?.controller != handle?.controller ||
      oldWidget.handle?.textureId != handle?.textureId ||
      oldWidget.handle?.backdropKey != handle?.backdropKey ||
      oldWidget.isInitializing != isInitializing;
}

/// Builds the exact [RuneGlCoverWallParams] matching Flutter's
/// `GradientContainer` and `fadeRadialGradient`.
RuneGlCoverWallParams buildCoverWallGlParams({
  required GradientParams gradientParams,
  required EffectParams effectParams,
  required Color color,
  required Color color2,
  required Color shadowColor,
  required Color backgroundColor,
  required bool isDark,
  required double scrimFrom,
  double scrimTo = 1.0,
  double scrimRadius = 1.5,
}) {
  return RuneGlCoverWallParams(
    colorR: color.r,
    colorG: color.g,
    colorB: color.b,
    color2R: color2.r,
    color2G: color2.g,
    color2B: color2.b,
    shadowR: shadowColor.r,
    shadowG: shadowColor.g,
    shadowB: shadowColor.b,
    bgR: backgroundColor.r,
    bgG: backgroundColor.g,
    bgB: backgroundColor.b,
    multX: gradientParams.multX,
    multY: gradientParams.multY,
    hueDeg: 180.0,
    brightness: gradientParams.brightness,
    mouseInfluence: effectParams.mouseInfluence,
    scale: effectParams.scale,
    noise: effectParams.noise,
    bw: effectParams.bw,
    mouseX: 0.0,
    mouseY: 0.0,
    scrimFrom: scrimFrom,
    scrimTo: scrimTo,
    scrimRadius: scrimRadius,
    isDark: isDark,
  );
}

/// Computes the target pixel dimensions for the static cover-wall mosaic,
/// preserving aspect ratio while capping the longest edge at
/// [kMaxCoverWallMosaicDimension].
@visibleForTesting
({int width, int height, double scale}) computeCoverWallMosaicSize({
  required double logicalWidth,
  required double logicalHeight,
  required double devicePixelRatio,
}) {
  final safeW = max(logicalWidth, 2.0);
  final safeH = max(logicalHeight, 2.0);
  final rawW = safeW * devicePixelRatio;
  final rawH = safeH * devicePixelRatio;
  final longest = max(rawW, rawH);
  final capScale = longest > kMaxCoverWallMosaicDimension
      ? kMaxCoverWallMosaicDimension / longest
      : 1.0;
  final width = clampRuneGlDimension((rawW * capScale).round());
  final height = clampRuneGlDimension((rawH * capScale).round());
  return (
    width: width,
    height: height,
    scale: width / safeW,
  );
}

/// Hosts a single OpenGL ES 3.0 `cover_wall` scene (and optional lyrics
/// overlay) inside one EGL context and Flutter [Texture] on Android.
///
/// Falls back to calling [builder] with `null` on non-Android platforms or if
/// native GL initialization fails.
class UnifiedCoverWallGlSurface extends StatefulWidget {
  const UnifiedCoverWallGlSurface({
    super.key,
    required this.gradientParams,
    required this.effectParams,
    required this.color,
    required this.color2,
    required this.shadowColor,
    required this.backgroundColor,
    required this.isDark,
    required this.scrimFrom,
    this.scrimTo = 1.0,
    this.scrimRadius = 1.5,
    this.seed = 42,
    this.gap = 2,
    this.enableLyricsOverlay = false,
    this.active = true,
    required this.builder,
    this.enableNativeGl,
    this.glControllerFactory,
    this.loadPaths,
    this.loadImage,
  });

  final GradientParams gradientParams;
  final EffectParams effectParams;
  final Color color;
  final Color color2;
  final Color shadowColor;
  final Color backgroundColor;
  final bool isDark;
  final double scrimFrom;
  final double scrimTo;
  final double scrimRadius;
  final int seed;
  final int gap;
  final bool enableLyricsOverlay;
  final bool active;

  /// Builds the widget tree placed over the unified GL texture (when [handle]
  /// is non-null) or the complete Flutter fallback tree (when [handle] is null).
  final Widget Function(
    BuildContext context,
    UnifiedCoverWallGlHandle? handle,
  )
  builder;

  @visibleForTesting
  final bool? enableNativeGl;

  @visibleForTesting
  final RuneGlTextureController Function()? glControllerFactory;

  @visibleForTesting
  final Future<List<String>> Function()? loadPaths;

  @visibleForTesting
  final Future<ui.Image> Function(String path, int decodeSize)? loadImage;

  /// Clears the process-local shared GL controller lease for isolated tests.
  @visibleForTesting
  static void debugResetSharedLease({bool disposeController = true}) =>
      _SharedCoverWallGlLease.reset(disposeController: disposeController);

  @override
  State<UnifiedCoverWallGlSurface> createState() =>
      _UnifiedCoverWallGlSurfaceState();
}

class _UnifiedCoverWallGlSurfaceState extends State<UnifiedCoverWallGlSurface>
    with WidgetsBindingObserver {
  final GlobalKey _backdropKey = GlobalKey();

  RuneGlTextureController? _controller;
  int? _textureId;
  bool _initializing = false;
  bool _initFailed = false;
  bool _appPaused = false;
  bool _tickerEnabled = true;
  bool _disposed = false;
  bool? _lastPaused;

  int _lastPhysW = 0;
  int _lastPhysH = 0;
  RuneGlCoverWallParams? _lastParams;
  bool? _lastOverlayEnabled;

  List<String>? _coverPaths;
  bool _pathsLoaded = false;
  bool _loadingPaths = false;
  int _mosaicEpoch = 0;
  String? _lastMosaicKey;
  double _lastMosaicW = -1;
  double _lastMosaicH = -1;
  double _lastMosaicDpr = -1;
  int _lastMosaicSeed = -1;
  int _lastMosaicGap = -1;

  bool get _nativeGlEnabled =>
      widget.enableNativeGl ?? isUnifiedCoverWallGlSupportedByPlatform;

  static bool _isBackgroundState(AppLifecycleState? state) {
    return state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.detached;
  }

  bool get _shouldAnimate =>
      widget.active &&
      _nativeGlEnabled &&
      _textureId != null &&
      !_initFailed &&
      !_appPaused &&
      _tickerEnabled &&
      !_disposed;

  RuneGlCoverWallParams _currentParams() => buildCoverWallGlParams(
    gradientParams: widget.gradientParams,
    effectParams: widget.effectParams,
    color: widget.color,
    color2: widget.color2,
    shadowColor: widget.shadowColor,
    backgroundColor: widget.backgroundColor,
    isDark: widget.isDark,
    scrimFrom: widget.scrimFrom,
    scrimTo: widget.scrimTo,
    scrimRadius: widget.scrimRadius,
  );

  bool _paramsEqual(RuneGlCoverWallParams? a, RuneGlCoverWallParams b) {
    if (a == null) return false;
    return a.colorR == b.colorR &&
        a.colorG == b.colorG &&
        a.colorB == b.colorB &&
        a.color2R == b.color2R &&
        a.color2G == b.color2G &&
        a.color2B == b.color2B &&
        a.shadowR == b.shadowR &&
        a.shadowG == b.shadowG &&
        a.shadowB == b.shadowB &&
        a.bgR == b.bgR &&
        a.bgG == b.bgG &&
        a.bgB == b.bgB &&
        a.multX == b.multX &&
        a.multY == b.multY &&
        a.hueDeg == b.hueDeg &&
        a.brightness == b.brightness &&
        a.mouseInfluence == b.mouseInfluence &&
        a.scale == b.scale &&
        a.noise == b.noise &&
        a.bw == b.bw &&
        a.mouseX == b.mouseX &&
        a.mouseY == b.mouseY &&
        a.scrimFrom == b.scrimFrom &&
        a.scrimTo == b.scrimTo &&
        a.scrimRadius == b.scrimRadius &&
        a.timeOverride == b.timeOverride &&
        a.isDark == b.isDark;
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _appPaused = _isBackgroundState(WidgetsBinding.instance.lifecycleState);
    _tryClaimSharedLease();
  }

  bool _tryClaimSharedLease() {
    if (!_nativeGlEnabled || !_SharedCoverWallGlLease.canClaim) return false;
    _SharedCoverWallGlLease.cancelReleaseTimer();
    final leasedController = _SharedCoverWallGlLease.controller!;
    final leasedTextureId = _SharedCoverWallGlLease.textureId!;
    _SharedCoverWallGlLease.owned = true;
    _controller = leasedController;
    _textureId = leasedTextureId;
    _lastPhysW = _SharedCoverWallGlLease.physW;
    _lastPhysH = _SharedCoverWallGlLease.physH;
    _lastParams = _SharedCoverWallGlLease.lastParams;
    _lastOverlayEnabled = _SharedCoverWallGlLease.lastOverlayEnabled;
    _lastPaused = _SharedCoverWallGlLease.lastPaused;
    _coverPaths = _SharedCoverWallGlLease.coverPaths;
    _pathsLoaded = _SharedCoverWallGlLease.pathsLoaded;
    _lastMosaicKey = _SharedCoverWallGlLease.lastMosaicKey;
    _lastMosaicW = _SharedCoverWallGlLease.lastMosaicW;
    _lastMosaicH = _SharedCoverWallGlLease.lastMosaicH;
    _lastMosaicDpr = _SharedCoverWallGlLease.lastMosaicDpr;
    _lastMosaicSeed = _SharedCoverWallGlLease.lastMosaicSeed;
    _lastMosaicGap = _SharedCoverWallGlLease.lastMosaicGap;
    _syncParams();
    _syncOverlayEnabled();
    return true;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _tickerEnabled = TickerMode.valuesOf(context).enabled;
    _syncPaused();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    final paused = _isBackgroundState(state);
    if (paused == _appPaused) return;
    _appPaused = paused;
    _syncPaused();
  }

  @override
  void didUpdateWidget(covariant UnifiedCoverWallGlSurface oldWidget) {
    super.didUpdateWidget(oldWidget);
    _syncParams();
    _syncOverlayEnabled();
    _syncPaused();
  }

  @override
  void dispose() {
    _disposed = true;
    _mosaicEpoch++;
    WidgetsBinding.instance.removeObserver(this);
    final controller = _controller;
    final textureId = _textureId;
    _controller = null;
    _textureId = null;
    _lastPaused = null;
    if (controller != null) {
      if (textureId != null &&
          !controller.isDisposed &&
          _SharedCoverWallGlLease.isCurrent(controller)) {
        _SharedCoverWallGlLease.release(
          owner: controller,
          newPhysW: _lastPhysW,
          newPhysH: _lastPhysH,
          params: _lastParams,
          overlayEnabled: _lastOverlayEnabled,
          paused: _lastPaused,
          paths: _coverPaths,
          newPathsLoaded: _pathsLoaded,
          mosaicKey: _lastMosaicKey,
          mosaicW: _lastMosaicW,
          mosaicH: _lastMosaicH,
          mosaicDpr: _lastMosaicDpr,
          mosaicSeed: _lastMosaicSeed,
          mosaicGap: _lastMosaicGap,
        );
      } else if (!controller.isDisposed) {
        unawaited(controller.dispose().catchError((Object _) {}));
      }
    }
    super.dispose();
  }

  void _syncPaused() {
    final controller = _controller;
    if (controller == null ||
        controller.isDisposed ||
        _textureId == null ||
        _disposed) {
      return;
    }
    final paused = !_shouldAnimate;
    if (_lastPaused == paused) return;
    _lastPaused = paused;
    unawaited(controller.setPaused(paused).catchError((Object _) {}));
  }

  void _maybeInitController(double logicalW, double logicalH, double dpr) {
    if (!_nativeGlEnabled || _initFailed || _initializing || _textureId != null) {
      return;
    }
    if (_tryClaimSharedLease()) {
      _syncSize(logicalW, logicalH, dpr);
      _syncPaused();
      if (mounted && !_disposed) {
        setState(() {});
      }
      _ensureCoverPathsAndMosaic(logicalW, logicalH, dpr);
      return;
    }
    final physW = clampRuneGlDimension((logicalW * dpr).round());
    final physH = clampRuneGlDimension((logicalH * dpr).round());
    if (physW < 2 || physH < 2) return;

    _initializing = true;
    _lastPhysW = physW;
    _lastPhysH = physH;
    final controller =
        (widget.glControllerFactory ?? RuneGlTextureController.new)();
    _controller = controller;
    unawaited(
      _initController(controller, physW, physH, logicalW, logicalH, dpr),
    );
  }

  Future<void> _initController(
    RuneGlTextureController controller,
    int physW,
    int physH,
    double logicalW,
    double logicalH,
    double dpr,
  ) async {
    try {
      final id = await controller.create(
        width: physW,
        height: physH,
        shaderDir: '',
        assetDir: '',
        sceneId: kUnifiedCoverWallGlSceneId,
      );
      if (_disposed ||
          controller.isDisposed ||
          !identical(_controller, controller)) {
        await controller.dispose().catchError((Object _) {});
        return;
      }
      final params = _currentParams();
      await controller.setCoverWallParams(params);
      _lastParams = params;
      await controller.setLyricsOverlayEnabled(widget.enableLyricsOverlay);
      _lastOverlayEnabled = widget.enableLyricsOverlay;

      if (!mounted ||
          _disposed ||
          controller.isDisposed ||
          !identical(_controller, controller)) {
        await controller.dispose().catchError((Object _) {});
        return;
      }
      _SharedCoverWallGlLease.registerOwned(
        newController: controller,
        newTextureId: id,
        newPhysW: physW,
        newPhysH: physH,
        params: params,
        overlayEnabled: widget.enableLyricsOverlay,
        paused: false,
      );
      setState(() {
        _textureId = id;
        _initializing = false;
      });
      _lastPaused = false;
      _syncPaused();
      _ensureCoverPathsAndMosaic(logicalW, logicalH, dpr);
    } on MissingPluginException {
      _handleInitFailure(controller);
    } on PlatformException {
      _handleInitFailure(controller);
    } catch (_) {
      _handleInitFailure(controller);
    }
  }

  void _handleInitFailure(RuneGlTextureController controller) {
    if (identical(_controller, controller)) {
      _controller = null;
    }
    unawaited(controller.dispose().catchError((Object _) {}));
    if (!mounted || _disposed) return;
    setState(() {
      _textureId = null;
      _initializing = false;
      _initFailed = true;
    });
    _lastPaused = null;
  }

  void _syncSize(double logicalW, double logicalH, double dpr) {
    final controller = _controller;
    if (controller == null || _textureId == null || _disposed) return;
    final physW = clampRuneGlDimension((logicalW * dpr).round());
    final physH = clampRuneGlDimension((logicalH * dpr).round());
    if (physW != _lastPhysW || physH != _lastPhysH) {
      _lastPhysW = physW;
      _lastPhysH = physH;
      unawaited(controller.resize(physW, physH));
    }
  }

  void _syncParams() {
    final controller = _controller;
    if (controller == null || _textureId == null || _disposed) return;
    final params = _currentParams();
    if (_paramsEqual(_lastParams, params)) return;
    _lastParams = params;
    unawaited(controller.setCoverWallParams(params));
  }

  void _syncOverlayEnabled() {
    final controller = _controller;
    if (controller == null || _textureId == null || _disposed) return;
    if (_lastOverlayEnabled == widget.enableLyricsOverlay) return;
    _lastOverlayEnabled = widget.enableLyricsOverlay;
    unawaited(controller.setLyricsOverlayEnabled(widget.enableLyricsOverlay));
  }

  void _ensureCoverPathsAndMosaic(
    double logicalW,
    double logicalH,
    double dpr,
  ) {
    final controller = _controller;
    if (controller == null || _textureId == null || _disposed) return;
    if (!_pathsLoaded) {
      if (_loadingPaths) return;
      _loadingPaths = true;
      unawaited(
        _loadCoverPaths().then((paths) {
          _loadingPaths = false;
          if (_disposed || !mounted) return;
          _pathsLoaded = true;
          _coverPaths = paths;
          _maybeRasterizeMosaic(logicalW, logicalH, dpr);
        }),
      );
      return;
    }
    _maybeRasterizeMosaic(logicalW, logicalH, dpr);
  }

  Future<List<String>> _loadCoverPaths() async {
    try {
      if (widget.loadPaths != null) {
        return (await widget.loadPaths!()).toSet().toList();
      }
      final String count =
          await SettingsManager().getValue<String?>(kRandomCoverWallCountKey) ??
          coverCount;
      final parsedCount = int.tryParse(count) ?? 40;
      final queryResult = await queryMixTracks(
        QueryList([
          ("lib::random", parsedCount.toString()),
          ("filter::with_cover_art", "true"),
        ]),
        0,
        parsedCount,
      );
      return queryResult.map((x) => x.coverArtPath).toSet().toList();
    } on RequestFailure {
      return const [];
    } catch (_) {
      return const [];
    }
  }

  void _maybeRasterizeMosaic(double logicalW, double logicalH, double dpr) {
    final controller = _controller;
    final paths = _coverPaths;
    if (controller == null || _textureId == null || paths == null || _disposed) {
      return;
    }
    if (logicalW < 2 || logicalH < 2) return;

    final key =
        '${paths.length}|${logicalW.round()}x${logicalH.round()}|${dpr.toStringAsFixed(2)}|${widget.seed}|${widget.gap}|${paths.join(',')}';
    _lastMosaicW = logicalW;
    _lastMosaicH = logicalH;
    _lastMosaicDpr = dpr;
    _lastMosaicSeed = widget.seed;
    _lastMosaicGap = widget.gap;
    if (_lastMosaicKey == key) return;
    _lastMosaicKey = key;

    final epoch = ++_mosaicEpoch;
    if (paths.isEmpty) {
      unawaited(controller.clearCoverWallTexture());
      return;
    }

    unawaited(
      _rasterizeAndUploadMosaic(
        epoch: epoch,
        controller: controller,
        paths: paths,
        logicalW: logicalW,
        logicalH: logicalH,
        dpr: dpr,
      ),
    );
  }

  Future<void> _rasterizeAndUploadMosaic({
    required int epoch,
    required RuneGlTextureController controller,
    required List<String> paths,
    required double logicalW,
    required double logicalH,
    required double dpr,
  }) async {
    final constraints = BoxConstraints(maxWidth: logicalW, maxHeight: logicalH);
    final gridSize = calculateCoverWallGridSize(constraints);
    final decodeSize = min(
      nearestPowerOfTwo(gridSize.ceil() * maxRandomGridConfigSize * dpr.ceil()),
      maxDecodeSize,
    );
    final images = List<ui.Image?>.filled(paths.length, null);
    var nextIndex = 0;

    Future<void> worker() async {
      while (nextIndex < paths.length && !_disposed && epoch == _mosaicEpoch) {
        final i = nextIndex++;
        final path = paths[i];
        try {
          final ui.Image loaded = widget.loadImage != null
              ? await widget.loadImage!(path, decodeSize)
              : await loadAndResizeImage(path, decodeSize);
          if (_disposed || epoch != _mosaicEpoch) {
            loaded.dispose();
            return;
          }
          images[i] = loaded;
        } catch (err) {
          error$('Error loading cover wall image: $err');
        }
      }
    }

    ui.Image? mosaicImage;
    try {
      await Future.wait(
        List<Future<void>>.generate(
          min(maxConcurrentDecodes, paths.length),
          (_) => worker(),
        ),
      );
      if (_disposed || epoch != _mosaicEpoch) return;

      final mosaic = computeCoverWallMosaicSize(
        logicalWidth: logicalW,
        logicalHeight: logicalH,
        devicePixelRatio: dpr,
      );
      final grid = generateTilesOfSize(
        constraints,
        paths.length,
        widget.seed,
        decodeSize,
      );
      final painter = CoverWallBackgroundPainter(
        gridSize: gridSize.ceil(),
        gap: widget.gap,
        images: images,
        grid: grid,
      );

      final recorder = ui.PictureRecorder();
      final canvas = Canvas(
        recorder,
        Rect.fromLTWH(0, 0, mosaic.width.toDouble(), mosaic.height.toDouble()),
      );
      canvas.scale(mosaic.scale, mosaic.scale);
      painter.paint(canvas, Size(logicalW, logicalH));

      final picture = recorder.endRecording();
      try {
        mosaicImage = await picture.toImage(mosaic.width, mosaic.height);
      } finally {
        picture.dispose();
      }
      if (_disposed || epoch != _mosaicEpoch) return;

      final byteData = await mosaicImage.toByteData(
        format: ui.ImageByteFormat.rawRgba,
      );
      if (byteData == null || _disposed || epoch != _mosaicEpoch) return;

      final rgba = byteData.buffer.asUint8List(
        byteData.offsetInBytes,
        byteData.lengthInBytes,
      );
      await controller.uploadCoverWallTexture(
        width: mosaic.width,
        height: mosaic.height,
        rgba: rgba,
      );
    } finally {
      mosaicImage?.dispose();
      for (final img in images) {
        img?.dispose();
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    if (!_nativeGlEnabled || _initFailed) {
      return UnifiedCoverWallGlScope(
        handle: null,
        child: widget.builder(context, null),
      );
    }

    final dpr = MediaQuery.devicePixelRatioOf(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        final width = constraints.maxWidth;
        final height = constraints.maxHeight;
        final hasSize =
            width >= 2 && height >= 2 && width.isFinite && height.isFinite;

        if (hasSize) {
          if (_textureId == null && !_initializing) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (!mounted || _disposed) return;
              _maybeInitController(width, height, dpr);
            });
          } else if (_textureId != null) {
            _syncSize(width, height, dpr);
            _syncParams();
            _syncOverlayEnabled();
            final needsMosaicCheck =
                (!_pathsLoaded && !_loadingPaths) ||
                _lastMosaicW != width ||
                _lastMosaicH != height ||
                _lastMosaicDpr != dpr ||
                _lastMosaicSeed != widget.seed ||
                _lastMosaicGap != widget.gap;
            if (needsMosaicCheck) {
              WidgetsBinding.instance.addPostFrameCallback((_) {
                if (!mounted || _disposed) return;
                _ensureCoverPathsAndMosaic(width, height, dpr);
              });
            }
          }
        }

        final controller = _controller;
        final textureId = _textureId;
        final handle = (controller != null && textureId != null)
            ? UnifiedCoverWallGlHandle(
                controller: controller,
                textureId: textureId,
                backdropKey: _backdropKey,
              )
            : null;

        if (handle == null) {
          return UnifiedCoverWallGlScope(
            handle: null,
            isInitializing: true,
            child: widget.builder(context, null),
          );
        }

        return UnifiedCoverWallGlScope(
          handle: handle,
          child: Stack(
            fit: StackFit.expand,
            children: [
              Positioned.fill(
                child: IgnorePointer(
                  child: Texture(
                    key: _backdropKey,
                    textureId: handle.textureId,
                  ),
                ),
              ),
              Positioned.fill(
                child: widget.builder(context, handle),
              ),
            ],
          ),
        );
      },
    );
  }
}
