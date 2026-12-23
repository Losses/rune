import 'dart:async';
import 'dart:ffi' as ffi;
import 'dart:io' show Directory, File, Platform;
import 'dart:typed_data';

import 'package:flutter/foundation.dart' show kReleaseMode;
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

/// Clamps a physical texture dimension to `[2, 8192]` and rounds odd values
/// down to an even integer so native 2x upscalers (`is_exact_2x`) hold
/// consistently across all platforms.
int clampRuneGlDimension(int value) => value.clamp(2, 8192) & ~1;

/// Immutable parameters for the unified native GL cover wall gradient and
/// fused radial scrim (`ActiveScene::CoverWall`).
@immutable
class RuneGlCoverWallParams {
  const RuneGlCoverWallParams({
    this.colorR = 0.28,
    this.colorG = 0.52,
    this.colorB = 0.90,
    this.color2R = 0.05,
    this.color2G = 0.12,
    this.color2B = 0.25,
    this.shadowR = 0.0,
    this.shadowG = 0.0,
    this.shadowB = 0.0,
    this.bgR = 0.0,
    this.bgG = 0.0,
    this.bgB = 0.0,
    this.multX = 2.0,
    this.multY = 2.0,
    this.hueDeg = 180.0,
    this.brightness = 1.0,
    this.mouseInfluence = -0.2,
    this.scale = 1.25,
    this.noise = 1.5,
    this.bw = 0.0,
    this.mouseX = 0.0,
    this.mouseY = 0.0,
    this.scrimFrom = 20.0 / 255.0,
    this.scrimTo = 1.0,
    this.scrimRadius = 1.5,
    this.timeOverride,
    this.isDark = true,
  });

  final double colorR;
  final double colorG;
  final double colorB;
  final double color2R;
  final double color2G;
  final double color2B;
  final double shadowR;
  final double shadowG;
  final double shadowB;
  final double bgR;
  final double bgG;
  final double bgB;
  final double multX;
  final double multY;
  final double hueDeg;
  final double brightness;
  final double mouseInfluence;
  final double scale;
  final double noise;
  final double bw;
  final double mouseX;
  final double mouseY;
  final double scrimFrom;
  final double scrimTo;
  final double scrimRadius;
  final double? timeOverride;
  final bool isDark;

  Float32List toFloat32List() {
    return Float32List.fromList(<double>[
      colorR,
      colorG,
      colorB,
      color2R,
      color2G,
      color2B,
      shadowR,
      shadowG,
      shadowB,
      bgR,
      bgG,
      bgB,
      multX,
      multY,
      hueDeg,
      brightness,
      mouseInfluence,
      scale,
      noise,
      bw,
      mouseX,
      mouseY,
      scrimFrom,
      scrimTo,
      scrimRadius,
      timeOverride ?? 0.0,
    ]);
  }
}

/// Progress snapshot reported by native stepped shader warmup.
@immutable
class RuneGlWarmupProgress {
  const RuneGlWarmupProgress({
    required this.active,
    required this.completedSteps,
    required this.totalSteps,
    required this.progress,
    required this.etaSeconds,
    required this.currentSceneId,
    required this.isComplete,
  });

  final bool active;
  final int completedSteps;
  final int totalSteps;

  /// Weighted progress in `0.0..=1.0`.
  final double progress;

  /// Calibrated remaining seconds, or `null` before calibration completes.
  final double? etaSeconds;

  /// Native scene index (`0..=9`), or `-1` when complete.
  final int currentSceneId;
  final bool isComplete;

  static RuneGlWarmupProgress? fromMap(Map<Object?, Object?>? map) {
    if (map == null) return null;
    final rawEta = (map['etaSeconds'] as num?)?.toDouble() ?? -1.0;
    return RuneGlWarmupProgress(
      active: map['active'] == true,
      completedSteps: (map['completedSteps'] as num?)?.toInt() ?? 0,
      totalSteps: (map['totalSteps'] as num?)?.toInt() ?? 0,
      progress: ((map['progress'] as num?)?.toDouble() ?? 0.0).clamp(0.0, 1.0),
      etaSeconds: rawEta >= 0.0 ? rawEta : null,
      currentSceneId: (map['currentSceneId'] as num?)?.toInt() ?? -1,
      isComplete: map['isComplete'] == true,
    );
  }
}

typedef _AllocFrameBufNative = ffi.Int64 Function(ffi.Size size);
typedef _AllocFrameBufDart = int Function(int size);
typedef _FreeFrameBufNative = ffi.Void Function(ffi.Int64 ptr);
typedef _FreeFrameBufDart = void Function(int ptr);
typedef _SetLyricsFrameNative =
    ffi.Int32 Function(
      ffi.Int64 handle,
      ffi.Pointer<ffi.Uint8> ptr,
      ffi.Size len,
    );
typedef _SetLyricsFrameDart =
    int Function(int handle, ffi.Pointer<ffi.Uint8> ptr, int len);

/// Direct C-ABI bypass for pushing binary lyrics frames on Android without
/// crossing `MethodChannel`, `StandardMethodCodec`, Android Main Thread, or JNI.
class RuneGlAndroidLyricsFfi {
  RuneGlAndroidLyricsFfi._(this._alloc, this._free, this._setFrame);

  final _AllocFrameBufDart _alloc;
  final _FreeFrameBufDart _free;
  final _SetLyricsFrameDart _setFrame;

  static RuneGlAndroidLyricsFfi? _cached;
  static bool _attempted = false;

  /// Loads `librune_gl_texture_android.so` once on Android and resolves the
  /// lyrics frame C-ABI entry points. Returns `null` if unavailable.
  static RuneGlAndroidLyricsFfi? tryOpen() {
    if (!Platform.isAndroid) return null;
    if (_attempted) return _cached;
    _attempted = true;
    try {
      final lib = ffi.DynamicLibrary.open('librune_gl_texture_android.so');
      final alloc = lib
          .lookupFunction<_AllocFrameBufNative, _AllocFrameBufDart>(
            'rune_gl_android_alloc_frame_buf',
          );
      final free = lib.lookupFunction<_FreeFrameBufNative, _FreeFrameBufDart>(
        'rune_gl_android_free_frame_buf',
      );
      final setFrame = lib
          .lookupFunction<_SetLyricsFrameNative, _SetLyricsFrameDart>(
            'rune_gl_android_lyrics_set_frame',
          );
      _cached = RuneGlAndroidLyricsFfi._(alloc, free, setFrame);
    } catch (_) {
      _cached = null;
    }
    return _cached;
  }

  /// Allocate a native byte buffer of [size] bytes. Returns `0` on failure.
  int allocBuffer(int size) => size <= 0 ? 0 : _alloc(size);

  /// Free a buffer previously returned by [allocBuffer].
  void freeBuffer(int address) {
    if (address != 0) _free(address);
  }

  /// Synchronously push [len] bytes at [ptr] to the native renderer [handle].
  /// Returns `true` when the native layer accepted the frame.
  bool setFrame(int handle, ffi.Pointer<ffi.Uint8> ptr, int len) {
    if (handle == 0 || len <= 0) return false;
    return _setFrame(handle, ptr, len) == 0;
  }
}

/// Controller managing a native OpenGL texture registered via `FlTextureGL`.
class RuneGlTextureController {
  static const MethodChannel _channel = MethodChannel('rune_gl_texture');

  int? _textureId;
  int? _nativeHandle;
  bool _nativeHandleQueried = false;
  bool _disposed = false;

  /// The Flutter texture identifier returned by `create`, or `null` if not
  /// yet initialized or already disposed.
  int? get textureId => _textureId;

  /// Whether this controller has been disposed.
  bool get isDisposed => _disposed;

  /// Create and register a native GL texture on the host platform.
  Future<int> create({
    required int width,
    required int height,
    required String shaderDir,
    required String assetDir,
    String? cacheDir,
    String sceneId = 'growth',
  }) async {
    if (_disposed) {
      throw StateError('RuneGlTextureController is already disposed');
    }
    final id = await _channel.invokeMethod<int>('create', <String, Object?>{
      'width': clampRuneGlDimension(width),
      'height': clampRuneGlDimension(height),
      'shaderDir': shaderDir,
      'assetDir': assetDir,
      'cacheDir': cacheDir,
      'sceneId': sceneId,
    });
    if (id == null) {
      throw PlatformException(
        code: 'CREATE_NULL',
        message: 'Native rune_gl_texture create returned null textureId',
      );
    }
    if (_disposed) {
      unawaited(
        _channel
            .invokeMethod<void>('dispose', <String, Object>{
              'textureId': id,
            })
            .catchError((Object _) {}),
      );
      throw StateError('RuneGlTextureController disposed during create');
    }
    _textureId = id;
    return id;
  }

  /// Resize the native GL texture's render target dimensions.
  Future<void> resize(int width, int height) async {
    final id = _textureId;
    if (_disposed || id == null) return;
    await _channel.invokeMethod<void>('resize', <String, Object>{
      'textureId': id,
      'width': clampRuneGlDimension(width),
      'height': clampRuneGlDimension(height),
    });
  }

  /// Switch the active native GL scene (`"growth"`, `"validation"`, etc.).
  Future<void> setScene(String sceneId) async {
    final id = _textureId;
    if (_disposed || id == null) return;
    await _channel.invokeMethod<void>('setScene', <String, Object>{
      'textureId': id,
      'sceneId': sceneId,
    });
  }

  /// Notify Flutter's texture registrar that a new frame should be populated.
  Future<void> markFrameAvailable() async {
    final id = _textureId;
    if (_disposed || id == null) return;
    await _channel.invokeMethod<void>('markFrameAvailable', <String, Object>{
      'textureId': id,
    });
  }

  /// Query the host platform's default shader cache directory when Dart cannot
  /// resolve it directly (for example Android `context.cacheDir`).
  Future<String?> getCacheDir() async {
    if (_disposed) return null;
    try {
      final dir = await _channel.invokeMethod<String>('getCacheDir');
      return (dir != null && dir.isNotEmpty) ? dir : null;
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }

  /// Start a stepped foreground shader warmup session for [tier] (`0..=3`).
  ///
  /// Returns `null` if the host platform does not implement stepped warmup.
  Future<RuneGlWarmupProgress?> startWarmup(int tier) async {
    final id = _textureId;
    if (_disposed || id == null) return null;
    try {
      final raw = await _channel.invokeMethod<Map<Object?, Object?>>(
        'startWarmup',
        <String, Object>{
          'textureId': id,
          'tier': tier.clamp(0, 3),
        },
      );
      return RuneGlWarmupProgress.fromMap(raw);
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }

  /// Query the current foreground shader warmup progress, or `null` if no
  /// warmup session has been started.
  Future<RuneGlWarmupProgress?> getWarmupProgress() async {
    final id = _textureId;
    if (_disposed || id == null) return null;
    try {
      final raw = await _channel.invokeMethod<Map<Object?, Object?>>(
        'getWarmupProgress',
        <String, Object>{
          'textureId': id,
        },
      );
      return RuneGlWarmupProgress.fromMap(raw);
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }

  /// Upload a premultiplied RGBA8 lyric line bitmap into the native GL cache.
  Future<bool> uploadLyricLine({
    required int lineId,
    required int width,
    required int height,
    required Uint8List rgba,
  }) async {
    final id = _textureId;
    if (_disposed || id == null) return false;
    try {
      final ok = await _channel.invokeMethod<bool>(
        'lyricsUploadLine',
        <String, Object>{
          'textureId': id,
          'lineId': lineId,
          'width': width,
          'height': height,
          'rgba': rgba,
        },
      );
      return ok == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  /// Remove a cached lyric line texture from the native GL cache.
  Future<bool> removeLyricLine(int lineId) async {
    final id = _textureId;
    if (_disposed || id == null) return false;
    try {
      final ok = await _channel.invokeMethod<bool>(
        'lyricsRemoveLine',
        <String, Object>{
          'textureId': id,
          'lineId': lineId,
        },
      );
      return ok == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  /// Clear all cached lyric line textures and reset the active lyric frame.
  Future<bool> clearLyricLines() async {
    final id = _textureId;
    if (_disposed || id == null) return false;
    try {
      final ok = await _channel.invokeMethod<bool>(
        'lyricsClear',
        <String, Object>{
          'textureId': id,
        },
      );
      return ok == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  /// Send a compact little-endian binary lyric frame packet to the native renderer.
  Future<bool> setLyricFrame(Uint8List frameBytes) async {
    final id = _textureId;
    if (_disposed || id == null) return false;
    try {
      final ok = await _channel.invokeMethod<bool>(
        'lyricsSetFrame',
        <String, Object>{
          'textureId': id,
          'frame': frameBytes,
        },
      );
      return ok == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  /// Enable or disable compositing the native GL lyrics overlay on top of any
  /// active background scene inside the same FBO and EGL context.
  Future<bool> setLyricsOverlayEnabled(bool enabled) async {
    final id = _textureId;
    if (_disposed || id == null) return false;
    try {
      final ok = await _channel.invokeMethod<bool>(
        'lyricsSetOverlayEnabled',
        <String, Object>{
          'textureId': id,
          'enabled': enabled,
        },
      );
      return ok == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  /// Update parameters for the native GL cover wall gradient and fused scrim.
  Future<bool> setCoverWallParams(RuneGlCoverWallParams params) async {
    final id = _textureId;
    if (_disposed || id == null) return false;
    try {
      final ok = await _channel.invokeMethod<bool>(
        'coverWallSetParams',
        <String, Object>{
          'textureId': id,
          'floats': params.toFloat32List(),
          'hasTimeOverride': params.timeOverride != null,
          'isDark': params.isDark,
        },
      );
      return ok == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  /// Upload a static RGBA8 cover-wall mosaic image for GPU compositing.
  Future<bool> uploadCoverWallTexture({
    required int width,
    required int height,
    required Uint8List rgba,
  }) async {
    final id = _textureId;
    if (_disposed || id == null) return false;
    try {
      final ok = await _channel.invokeMethod<bool>(
        'coverWallUploadTexture',
        <String, Object>{
          'textureId': id,
          'width': width,
          'height': height,
          'rgba': rgba,
        },
      );
      return ok == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  /// Pause or resume native self-paced animation (such as `cover_wall`).
  Future<void> setPaused(bool paused) async {
    final id = _textureId;
    if (_disposed || id == null) return;
    try {
      await _channel.invokeMethod<void>('setPaused', <String, Object>{
        'textureId': id,
        'paused': paused,
      });
    } on MissingPluginException {
      // Unsupported platform or test fake.
    } on PlatformException {
      // Ignore transient platform channel errors on teardown.
    }
  }

  /// Clear any uploaded cover-wall mosaic texture so the shader falls back to
  /// the pure procedural gradient background.
  Future<bool> clearCoverWallTexture() async {
    final id = _textureId;
    if (_disposed || id == null) return false;
    try {
      final ok = await _channel.invokeMethod<bool>(
        'coverWallClearTexture',
        <String, Object>{
          'textureId': id,
        },
      );
      return ok == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  /// Query the opaque native renderer handle address once for direct `dart:ffi`
  /// calls on Android. Returns `null` on unsupported platforms or errors.
  Future<int?> getNativeHandle() async {
    if (_nativeHandleQueried) return _nativeHandle;
    final id = _textureId;
    if (_disposed || id == null) return null;
    _nativeHandleQueried = true;
    try {
      final handle = await _channel.invokeMethod<int>(
        'getNativeHandle',
        <String, Object>{
          'textureId': id,
        },
      );
      _nativeHandle = (handle != null && handle != 0) ? handle : null;
      return _nativeHandle;
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }

  /// Unregister and destroy the native GL texture and its renderer handle.
  Future<void> dispose() async {
    if (_disposed) return;
    _disposed = true;
    _nativeHandle = null;
    final id = _textureId;
    _textureId = null;
    if (id != null) {
      await _channel.invokeMethod<void>('dispose', <String, Object>{
        'textureId': id,
      });
    }
  }
}

/// Widget that hosts a native OpenGL visualizer surface via Flutter [Texture]
/// and drives frame updates with a [Ticker] while [active] is true.
class RuneGlTextureView extends StatefulWidget {
  const RuneGlTextureView({
    super.key,
    required this.sceneId,
    this.shaderDir,
    this.assetDir,
    this.cacheDir,
    this.active = true,
    this.targetWidth,
    this.targetHeight,
    this.filterQuality = FilterQuality.low,
    this.shouldRenderFrame,
    this.sleepAfterTick,
    this.onTextureReady,
    this.onTextureIdChanged,
    this.onFrameRendered,
    this.onError,
    this.warmupOnFirstOpen = false,
    this.warmupTier = 2,
    this.onWarmupProgress,
  });

  /// Native GL scene identifier (`"armillary"`, `"growth"`, `"validation"`, etc.).
  final String sceneId;

  /// Directory containing `*.frag` / `*.glsl` visualizer shaders.
  final String? shaderDir;

  /// Directory containing `assets/visualizer` PNG textures.
  final String? assetDir;

  /// Optional directory for GL program binary caching.
  final String? cacheDir;

  /// Whether the ticker should request new frames.
  final bool active;

  /// Optional explicit physical render width in pixels (clamped to `2..=8192`).
  /// When both [targetWidth] and [targetHeight] are provided, they override
  /// the raw `size * devicePixelRatio` calculation so the caller can enforce
  /// tier render scaling and resolution caps.
  final int? targetWidth;

  /// Optional explicit physical render height in pixels (clamped to `2..=8192`).
  final int? targetHeight;

  /// Sampling quality used by Flutter's [Texture] widget when scaling the
  /// native GL output onto the display (e.g., [FilterQuality.none] for pixel
  /// art scenes like Paperclip, [FilterQuality.low] for downscaled tiers).
  final FilterQuality filterQuality;

  /// Optional frame-pacing predicate invoked with the current VSync frame
  /// timestamp (`SchedulerBinding.instance.currentFrameTimeStamp`). When it
  /// returns `false`, `markFrameAvailable` is skipped for this tick.
  final bool Function(Duration frameTime)? shouldRenderFrame;

  /// Optional ticker-sleep callback invoked after each tick. When it returns a
  /// non-null duration, the ticker stops and restarts after that wait so
  /// lower-FPS tiers avoid waking Flutter on intermediate refreshes.
  final Duration? Function()? sleepAfterTick;

  /// Optional callback invoked once the native GL texture is created and ready.
  final VoidCallback? onTextureReady;

  /// Optional callback invoked when the underlying Flutter texture id is
  /// created (non-null) or cleared on error/dispose (`null`).
  final ValueChanged<int?>? onTextureIdChanged;

  /// Optional callback invoked after each successful `markFrameAvailable` call.
  final VoidCallback? onFrameRendered;

  /// Optional callback invoked when native GL texture creation fails.
  final void Function(Object error)? onError;

  /// When `true`, automatically starts stepped foreground shader warmup on
  /// first open if `<cache_dir>/warmup_manifest.json` does not exist yet.
  final bool warmupOnFirstOpen;

  /// Target tier (`0..=3`) passed to native `startWarmup`.
  final int warmupTier;

  /// Optional callback invoked as stepped foreground warmup advances.
  final ValueChanged<RuneGlWarmupProgress>? onWarmupProgress;

  /// Resolve the default persistent shader cache directory for the host OS.
  static String resolveDefaultCacheDir() {
    if (Platform.isAndroid) {
      return '';
    }
    final sep = Platform.pathSeparator;
    if (Platform.isWindows) {
      final localAppData = Platform.environment['LOCALAPPDATA'];
      if (localAppData != null && localAppData.isNotEmpty) {
        return '$localAppData${sep}Rune${sep}shader_cache';
      }
    } else if (Platform.isLinux) {
      final xdgCache = Platform.environment['XDG_CACHE_HOME'];
      if (xdgCache != null && xdgCache.isNotEmpty) {
        return '$xdgCache${sep}rune${sep}gl_program_cache';
      }
      final home = Platform.environment['HOME'];
      if (home != null && home.isNotEmpty) {
        return '$home$sep.cache${sep}rune${sep}gl_program_cache';
      }
    } else if (Platform.isMacOS || Platform.isIOS) {
      final home = Platform.environment['HOME'];
      if (home != null && home.isNotEmpty) {
        return '$home${sep}Library${sep}Caches${sep}Rune${sep}gl_program_cache';
      }
    }
    return '${Directory.systemTemp.path}${sep}rune_gl_program_cache';
  }

  @override
  State<RuneGlTextureView> createState() => _RuneGlTextureViewState();
}

class _RuneGlTextureViewState extends State<RuneGlTextureView>
    with SingleTickerProviderStateMixin {
  final RuneGlTextureController _controller = RuneGlTextureController();
  late final Ticker _ticker;
  Timer? _wakeTimer;

  int? _textureId;
  bool _creating = false;
  bool _frameInFlight = false;
  bool _warmingUp = false;
  bool _warmupNotifiedActive = false;
  bool _warmupPollInFlight = false;
  int _sceneEpoch = 0;
  int _lastWidth = 0;
  int _lastHeight = 0;
  String? _error;

  @override
  void initState() {
    super.initState();
    _ticker = createTicker(_onTick);
  }

  void _cancelWakeTimer() {
    _wakeTimer?.cancel();
    _wakeTimer = null;
  }

  void _applyScene(String targetScene) {
    final epoch = ++_sceneEpoch;
    unawaited(
      _controller
          .setScene(targetScene)
          .then((_) {
            if (!mounted || _controller.isDisposed || _sceneEpoch != epoch) {
              return;
            }
            if (_error != null) {
              setState(() {
                _error = null;
              });
              _syncTicker();
            }
            widget.onTextureReady?.call();
          })
          .catchError((Object err, StackTrace st) {
            if (!mounted || _controller.isDisposed || _sceneEpoch != epoch) {
              return;
            }
            debugPrint(
              'RuneGlTextureView: failed to switch scene to $targetScene: $err',
            );
            widget.onError?.call(err);
          }),
    );
  }

  @override
  void didUpdateWidget(covariant RuneGlTextureView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.sceneId != widget.sceneId && _textureId != null) {
      _applyScene(widget.sceneId);
    }
    if (widget.sleepAfterTick == null || !widget.active) {
      _cancelWakeTimer();
    }
    _syncTicker();
  }

  @override
  void dispose() {
    _cancelWakeTimer();
    _ticker.stop();
    _ticker.dispose();
    final hadTexture = _textureId != null;
    _textureId = null;
    if (hadTexture) {
      widget.onTextureIdChanged?.call(null);
    }
    unawaited(
      _controller.dispose().catchError((Object _) {
        // Ignore teardown errors when the platform plugin is unavailable.
      }),
    );
    super.dispose();
  }

  void _syncTicker() {
    final shouldRun = widget.active && _textureId != null && _error == null;
    if (shouldRun && !_ticker.isActive && _wakeTimer == null) {
      unawaited(_ticker.start());
    } else if (!shouldRun) {
      _cancelWakeTimer();
      if (_ticker.isActive) {
        _ticker.stop();
      }
    }
  }

  void _onTick(Duration _) {
    if (!widget.active || _textureId == null) return;
    if (_warmingUp) {
      if (!_frameInFlight) {
        _frameInFlight = true;
        unawaited(
          _controller
              .markFrameAvailable()
              .catchError((Object err) {
                debugPrint('RuneGlTextureView: warmup step tick failed: $err');
              })
              .whenComplete(() {
                _frameInFlight = false;
              }),
        );
      }
      if (!_warmupPollInFlight) {
        _warmupPollInFlight = true;
        unawaited(
          _controller
              .getWarmupProgress()
              .then((progress) {
                if (!mounted || _controller.isDisposed) return;
                if (progress == null ||
                    progress.isComplete ||
                    !progress.active) {
                  _warmingUp = false;
                  if (progress == null && _warmupNotifiedActive) {
                    _warmupNotifiedActive = false;
                    widget.onWarmupProgress?.call(
                      const RuneGlWarmupProgress(
                        active: false,
                        completedSteps: 0,
                        totalSteps: 0,
                        progress: 1.0,
                        etaSeconds: 0.0,
                        currentSceneId: -1,
                        isComplete: true,
                      ),
                    );
                    return;
                  }
                  _warmupNotifiedActive = false;
                } else {
                  _warmupNotifiedActive = true;
                }
                if (progress != null) {
                  widget.onWarmupProgress?.call(progress);
                }
              })
              .whenComplete(() {
                _warmupPollInFlight = false;
              }),
        );
      }
      return;
    }

    final frameTime = SchedulerBinding.instance.currentFrameTimeStamp;
    final due = widget.shouldRenderFrame?.call(frameTime) ?? true;
    if (due && !_frameInFlight) {
      _frameInFlight = true;
      unawaited(
        _controller
            .markFrameAvailable()
            .then((_) {
              if (!mounted || _controller.isDisposed) return;
              widget.onFrameRendered?.call();
            })
            .catchError((Object err) {
              debugPrint('RuneGlTextureView: markFrameAvailable failed: $err');
            })
            .whenComplete(() {
              _frameInFlight = false;
            }),
      );
    }

    final wait = widget.sleepAfterTick?.call();
    if (wait != null) {
      _ticker.stop();
      _wakeTimer?.cancel();
      _wakeTimer = Timer(wait, () {
        _wakeTimer = null;
        if (!mounted || _controller.isDisposed) return;
        if (widget.active &&
            _textureId != null &&
            _error == null &&
            !_ticker.isActive) {
          unawaited(_ticker.start());
        }
      });
    }
  }

  String _resolveShaderDir() {
    if (widget.shaderDir != null && widget.shaderDir!.isNotEmpty) {
      return widget.shaderDir!;
    }
    if (kReleaseMode && Platform.environment['RUNE_GL_HOT_RELOAD'] != '1') {
      // Release builds must use the GLSL sources embedded in visualizer-gl to
      // avoid shader-to-Rust ABI mismatches against loose files on disk unless
      // hot reload is explicitly opted in via RUNE_GL_HOT_RELOAD=1.
      return '';
    }
    if (Platform.isAndroid || Platform.isMacOS || Platform.isIOS) {
      // Android packages assets inside the APK and Apple platforms bundle them
      // inside App.framework; visualizer-gl falls back to embedded GLSL
      // sources when no loose shader directory is present.
      if (Platform.isMacOS && Directory('lib/shaders/visualizer').existsSync()) {
        return 'lib/shaders/visualizer';
      }
      return '';
    }
    const candidates = [
      'lib/shaders/visualizer',
      'data/flutter_assets/lib/shaders/visualizer',
    ];
    for (final path in candidates) {
      if (Directory(path).existsSync()) return path;
    }
    final exeDir = FileSystemEntityHelper.executableDir();
    if (exeDir != null) {
      final sep = Platform.pathSeparator;
      final bundled =
          '$exeDir${sep}data${sep}flutter_assets${sep}lib${sep}shaders${sep}visualizer';
      if (Directory(bundled).existsSync()) return bundled;
    }
    return 'lib/shaders/visualizer';
  }

  String _resolveAssetDir() {
    if (widget.assetDir != null && widget.assetDir!.isNotEmpty) {
      return widget.assetDir!;
    }
    if (Platform.isAndroid || Platform.isMacOS || Platform.isIOS) {
      // Android packages assets inside the APK and Apple platforms bundle them
      // inside App.framework; visualizer-gl falls back to embedded Growth PNG
      // textures when no loose asset directory is present.
      if (Platform.isMacOS && Directory('assets/visualizer').existsSync()) {
        return 'assets/visualizer';
      }
      return '';
    }
    const candidates = [
      'assets/visualizer',
      'data/flutter_assets/assets/visualizer',
    ];
    for (final path in candidates) {
      if (Directory(path).existsSync()) return path;
    }
    final exeDir = FileSystemEntityHelper.executableDir();
    if (exeDir != null) {
      final sep = Platform.pathSeparator;
      final bundled =
          '$exeDir${sep}data${sep}flutter_assets${sep}assets${sep}visualizer';
      if (Directory(bundled).existsSync()) return bundled;
    }
    return 'assets/visualizer';
  }

  String _resolveCacheDir() {
    if (widget.cacheDir != null && widget.cacheDir!.isNotEmpty) {
      return widget.cacheDir!;
    }
    return RuneGlTextureView.resolveDefaultCacheDir();
  }

  void _startFirstOpenWarmupForDir(String cacheDir) {
    if (cacheDir.isEmpty) return;
    final manifestPath =
        '$cacheDir${Platform.pathSeparator}warmup_manifest.json';
    if (File(manifestPath).existsSync()) return;

    _warmingUp = true;
    unawaited(
      _controller.startWarmup(widget.warmupTier).then((progress) {
        if (!mounted || _controller.isDisposed) return;
        if (progress == null || progress.isComplete || !progress.active) {
          _warmingUp = false;
          _warmupNotifiedActive = false;
        } else {
          _warmupNotifiedActive = true;
        }
        if (progress != null) {
          widget.onWarmupProgress?.call(progress);
        }
      }),
    );
  }

  void _maybeStartFirstOpenWarmup(String cacheDir) {
    if (!widget.warmupOnFirstOpen) return;
    if (cacheDir.isNotEmpty) {
      _startFirstOpenWarmupForDir(cacheDir);
      return;
    }
    if (Platform.isAndroid) {
      unawaited(
        _controller.getCacheDir().then((platformDir) {
          if (!mounted || _controller.isDisposed || platformDir == null) return;
          _startFirstOpenWarmupForDir(platformDir);
        }),
      );
    }
  }

  void _ensureSize(int width, int height) {
    if (width < 2 || height < 2) return;
    if (_textureId == null) {
      if (_creating || _error != null) return;
      _creating = true;
      _lastWidth = width;
      _lastHeight = height;
      final createdSceneId = widget.sceneId;
      final resolvedCacheDir = _resolveCacheDir();
      unawaited(
        _controller
            .create(
              width: width,
              height: height,
              shaderDir: _resolveShaderDir(),
              assetDir: _resolveAssetDir(),
              cacheDir: resolvedCacheDir,
              sceneId: createdSceneId,
            )
            .then((id) {
              if (!mounted || _controller.isDisposed) return;
              setState(() {
                _textureId = id;
                _creating = false;
              });
              widget.onTextureIdChanged?.call(id);
              _maybeStartFirstOpenWarmup(resolvedCacheDir);
              _syncTicker();
              if (widget.sceneId != createdSceneId) {
                _applyScene(widget.sceneId);
              } else {
                widget.onTextureReady?.call();
              }
            })
            .catchError((Object err) {
              if (!mounted || _controller.isDisposed) return;
              debugPrint(
                'RuneGlTextureView: failed to create native GL texture for ${widget.sceneId}: $err',
              );
              setState(() {
                _error = err.toString();
                _creating = false;
              });
              widget.onTextureIdChanged?.call(null);
              widget.onError?.call(err);
            }),
      );
      return;
    }

    if (width != _lastWidth || height != _lastHeight) {
      _lastWidth = width;
      _lastHeight = height;
      unawaited(
        _controller.resize(width, height).catchError((Object err) {
          debugPrint('RuneGlTextureView: resize failed: $err');
        }),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final dpr = MediaQuery.devicePixelRatioOf(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        final size = constraints.biggest;
        if (size.width > 0 && size.height > 0 && size.isFinite) {
          final physW = clampRuneGlDimension(
            widget.targetWidth ?? (size.width * dpr).round(),
          );
          final physH = clampRuneGlDimension(
            widget.targetHeight ?? (size.height * dpr).round(),
          );
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (!mounted) return;
            _ensureSize(physW, physH);
          });
        }

        final id = _textureId;
        if (id == null) {
          return const SizedBox.expand();
        }
        return Texture(
          textureId: id,
          filterQuality: widget.filterQuality,
        );
      },
    );
  }
}

/// Helper for locating bundled assets next to the running desktop executable.
class FileSystemEntityHelper {
  static String? executableDir() {
    try {
      final exe = Platform.resolvedExecutable;
      if (exe.isNotEmpty) {
        return File(exe).parent.path;
      }
    } catch (_) {
      // Ignore if platform does not expose resolvedExecutable.
    }
    return null;
  }
}
