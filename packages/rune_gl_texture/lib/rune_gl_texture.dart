import 'dart:async';
import 'dart:io' show Directory, File, Platform;

import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

/// Controller managing a native OpenGL texture registered via `FlTextureGL`.
class RuneGlTextureController {
  static const MethodChannel _channel = MethodChannel('rune_gl_texture');

  int? _textureId;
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
      'width': width.clamp(2, 8192),
      'height': height.clamp(2, 8192),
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
      'width': width.clamp(2, 8192),
      'height': height.clamp(2, 8192),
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

  /// Unregister and destroy the native GL texture and its renderer handle.
  Future<void> dispose() async {
    if (_disposed) return;
    _disposed = true;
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
    if (Platform.isAndroid) {
      // Let the Android plugin resolve Context.cacheDir for program caching.
      return '';
    }
    final sep = Platform.pathSeparator;
    if (Platform.isWindows) {
      final localAppData = Platform.environment['LOCALAPPDATA'];
      if (localAppData != null && localAppData.isNotEmpty) {
        return '$localAppData${sep}Rune${sep}shader_cache';
      }
    }
    return '${Directory.systemTemp.path}${sep}rune_gl_program_cache';
  }

  void _ensureSize(int width, int height) {
    if (width < 2 || height < 2) return;
    if (_textureId == null) {
      if (_creating || _error != null) return;
      _creating = true;
      _lastWidth = width;
      _lastHeight = height;
      final createdSceneId = widget.sceneId;
      unawaited(
        _controller
            .create(
              width: width,
              height: height,
              shaderDir: _resolveShaderDir(),
              assetDir: _resolveAssetDir(),
              cacheDir: _resolveCacheDir(),
              sceneId: createdSceneId,
            )
            .then((id) {
              if (!mounted || _controller.isDisposed) return;
              setState(() {
                _textureId = id;
                _creating = false;
              });
              widget.onTextureIdChanged?.call(id);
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
          final physW = (widget.targetWidth ?? (size.width * dpr).round())
              .clamp(2, 8192);
          final physH = (widget.targetHeight ?? (size.height * dpr).round())
              .clamp(2, 8192);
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
