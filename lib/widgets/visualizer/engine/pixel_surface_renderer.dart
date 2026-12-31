import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show visibleForTesting;

import '../../../bindings/bindings.dart';
import '../../../providers/visualizer_tier.dart';
import '../../../utils/rune_log.dart';
import '../visualizer_render_size.dart';
import 'scene_spec.dart';
import 'scene_uniforms.dart';
import 'tier_frame_pace.dart';

/// Shader asset scaling CPU-rasterized pixel-art scenes (`aquarium`,
/// `city_craft`, `endless_subway`) onto the physical canvas.
const String kPixelSurfaceShaderAsset =
    'lib/shaders/visualizer/pixel_surface_post.frag';

/// Default upper bound for loading the pixel-surface shader before recording
/// it as failed so a stalled load cannot wedge the renderer forever.
const Duration kDefaultShaderLoadTimeout = Duration(seconds: 30);

class _PixelSurfaceSnapshot {
  const _PixelSurfaceSnapshot({
    required this.surfaceImage,
    required this.uniforms,
    required this.physWidth,
    required this.physHeight,
    required this.time,
    required this.dt,
    required this.songTime,
    required this.seedNorm,
    required this.energy,
    required this.bass,
    required this.mid,
    required this.treble,
    required this.beat,
    required this.phase,
    required this.bpm,
    required this.onset,
    required this.tierNumber,
    required this.maxRaymarchSteps,
    required this.scale,
    required this.accentR,
    required this.accentG,
    required this.accentB,
    required this.hasAccent,
  });

  final ui.Image surfaceImage;
  final Float32List uniforms;
  final int physWidth;
  final int physHeight;
  final double time;
  final double dt;
  final double songTime;
  final double seedNorm;
  final double energy;
  final double bass;
  final double mid;
  final double treble;
  final double beat;
  final double phase;
  final double bpm;
  final double onset;
  final double tierNumber;
  final double maxRaymarchSteps;
  final double scale;
  final double accentR;
  final double accentG;
  final double accentB;
  final bool hasAccent;

  void dispose() {
    surfaceImage.dispose();
  }
}

typedef _DrawnKey = ({
  int frameIndex,
  String sceneId,
  ui.Image surfaceImage,
  int width,
  int height,
  VisualizerTier tier,
});

/// Renders CPU-rasterized pixel-art visualizer scenes (`aquarium`,
/// `city_craft`, `endless_subway`) directly onto a Flutter [ui.Canvas] using
/// [kPixelSurfaceShaderAsset], with asynchronous RGBA8 surface upload and zero
/// `toImageSync` readbacks.
class PixelSurfaceRenderer {
  PixelSurfaceRenderer({
    required this.onFrameReady,
    required this.onPerfStats,
    this.onShaderError,
    this.onUploadErrorChanged,
    this.shaderLoadTimeout = kDefaultShaderLoadTimeout,
    this.loadProgram,
    this.decodeSurface = _decodeRgba8,
    TierFramePace? pace,
  }) : _pace = pace ?? TierFramePace.shared;

  final void Function(double aspect) onFrameReady;
  final void Function(VisualizerPerfStats stats) onPerfStats;
  final void Function(String assetPath, String message)? onShaderError;

  /// Called when [sceneError] begins or ends because of an upload.
  final void Function()? onUploadErrorChanged;
  final Duration shaderLoadTimeout;
  final Future<ui.FragmentProgram> Function(String assetPath)? loadProgram;
  final Future<ui.Image> Function(Uint8List bytes, int width, int height)
  decodeSurface;

  /// How many uploads may fail in a row. One picture is tried as often, since no
  /// other comes while the music is paused.
  static const _uploadAttempts = 3;

  final SceneUniforms _sceneUniforms = SceneUniforms();
  final TierFramePace _pace;

  ui.FragmentProgram? _program;
  bool _loadingProgram = false;
  String? _programError;
  String? _uploadError;
  int _uploadFailures = 0;
  ui.FragmentShader? _surfaceShader;
  ui.FragmentShader? _previewShader;

  ui.Image? _currentSurface;
  Float32List? _currentUniforms;
  String? _currentSceneId;
  int _uploadGeneration = 0;
  bool _uploading = false;
  Uint8List? _pendingSurfaceBytes;
  int _pendingSurfaceWidth = 0;
  int _pendingSurfaceHeight = 0;
  Float32List? _pendingUniforms;
  String? _pendingSceneId;

  _PixelSurfaceSnapshot? _snapshot;
  _DrawnKey? _drawnKey;
  int? _uploadedFrameIndex;
  String? _uploadedSceneId;
  bool _disposed = false;

  int _lastFpsWindowUs = 0;
  int _windowFrames = 0;
  double _smoothedFrameMs = 0.0;

  @visibleForTesting
  int debugSurfaceUploads = 0;

  @visibleForTesting
  ui.Image? get debugSurfaceImage => _currentSurface;

  @visibleForTesting
  Float32List? get debugUniforms => _currentUniforms;

  @visibleForTesting
  String? get debugSceneId => _currentSceneId;

  /// Returns the error message if [kPixelSurfaceShaderAsset] failed to load
  /// for a CPU-surface [spec] or its latest picture could not be uploaded, or
  /// `null` otherwise.
  String? sceneError(SceneSpec spec) {
    if (!spec.isCpuSurface) return null;
    return _programError ?? _uploadError;
  }

  /// Preloads [kPixelSurfaceShaderAsset] for a CPU-surface scene.
  Future<void> prepareScene(SceneSpec spec) async {
    if (_disposed || !spec.isCpuSurface) return;
    await _ensureProgram();
  }

  /// Starts uploading the incoming CPU surface RGBA8 bytes as soon as the
  /// frame signal arrives so the GPU image is ready for the next vsync tick.
  void prefetchFrame({
    required SceneSpec spec,
    required VisualizerFrameSignal frame,
    required Uint8List? surfaceBytes,
    required ui.Size size,
    required double devicePixelRatio,
    required TierProfile profile,
  }) {
    if (_disposed || !spec.isCpuSurface) return;
    final (width, height) = visualizerPhysicalSize(size, devicePixelRatio);
    if (width < 2 || height < 2) return;
    _uploadIfNew(
      spec: spec,
      frame: frame,
      surfaceBytes: surfaceBytes,
      profile: profile,
      aspect: width / height,
    );
  }

  /// Prepares the latest CPU-surface snapshot for direct [paint] rendering.
  void renderFrame({
    required SceneSpec spec,
    required VisualizerFrameSignal frame,
    required Uint8List? surfaceBytes,
    required ui.Size size,
    required double devicePixelRatio,
    required TierProfile profile,
    Duration? frameTime,
  }) {
    if (_disposed || !spec.isCpuSurface) return;
    final (width, height) = visualizerPhysicalSize(size, devicePixelRatio);
    if (width < 2 || height < 2) return;

    final nowUs =
        frameTime?.inMicroseconds ?? DateTime.now().microsecondsSinceEpoch;
    final drawTime = frameTime ?? Duration(microseconds: nowUs);
    if (!_pace.due(drawTime, profile.targetFps)) {
      return;
    }

    if (_program == null) {
      unawaited(_ensureProgram());
      return;
    }

    final sw = Stopwatch()..start();
    final aspect = width / height;
    _uploadIfNew(
      spec: spec,
      frame: frame,
      surfaceBytes: surfaceBytes,
      profile: profile,
      aspect: aspect,
    );

    final surfaceImage = _currentSurface;
    final uniforms = _currentUniforms;
    if (_currentSceneId != spec.id ||
        surfaceImage == null ||
        uniforms == null) {
      return;
    }

    final drawnKey = (
      frameIndex: frame.frameIndex,
      sceneId: spec.id,
      surfaceImage: surfaceImage,
      width: width,
      height: height,
      tier: profile.tier,
    );
    if (_drawnKey == drawnKey && _snapshot != null) {
      return;
    }

    final prev = _snapshot;
    _snapshot = _PixelSurfaceSnapshot(
      surfaceImage: surfaceImage.clone(),
      uniforms: Float32List.fromList(uniforms),
      physWidth: width,
      physHeight: height,
      time: frame.time,
      dt: frame.dt,
      songTime: frame.songTime,
      seedNorm: (frame.seed & 0xFFFF) / 65535.0,
      energy: frame.energy,
      bass: frame.bass,
      mid: frame.mid,
      treble: frame.treble,
      beat: frame.beat,
      phase: frame.phase,
      bpm: frame.bpm,
      onset: frame.onset,
      tierNumber: profile.tier.number.toDouble(),
      maxRaymarchSteps: profile.maxRaymarchSteps.toDouble(),
      scale: profile.renderScale.clamp(0.25, 1.0),
      accentR: frame.accentR,
      accentG: frame.accentG,
      accentB: frame.accentB,
      hasAccent: frame.hasAccent,
    );
    prev?.dispose();

    _drawnKey = drawnKey;
    onFrameReady(aspect);

    sw.stop();
    final frameMs = sw.elapsedMicroseconds / 1000.0;
    _smoothedFrameMs = _smoothedFrameMs == 0.0
        ? frameMs
        : _smoothedFrameMs * 0.85 + frameMs * 0.15;

    _windowFrames++;
    if (_lastFpsWindowUs == 0) {
      _lastFpsWindowUs = nowUs;
    } else if (nowUs - _lastFpsWindowUs >= 500000) {
      final secs = (nowUs - _lastFpsWindowUs) / 1000000.0;
      final fps = _windowFrames / secs;
      _windowFrames = 0;
      _lastFpsWindowUs = nowUs;
      onPerfStats(
        VisualizerPerfStats(
          fps: fps,
          frameMs: _smoothedFrameMs,
          renderScale: 1.0,
          activePasses: 1,
          effectiveTier: profile.tier,
        ),
      );
    }
  }

  /// Paints the latest CPU pixel-art surface directly onto [canvas].
  void paint(ui.Canvas canvas, ui.Size size, {bool preview = false}) {
    final snap = _snapshot;
    final prog = _program;
    if (_disposed ||
        snap == null ||
        prog == null ||
        size.width < 1 ||
        size.height < 1) {
      return;
    }

    final shader = preview
        ? (_previewShader ??= prog.fragmentShader())
        : (_surfaceShader ??= prog.fragmentShader());

    shader
      ..setFloat(0, snap.physWidth.toDouble())
      ..setFloat(1, snap.physHeight.toDouble())
      ..setFloat(2, snap.time)
      ..setFloat(3, snap.dt)
      ..setFloat(4, snap.songTime)
      ..setFloat(5, snap.seedNorm)
      ..setFloat(6, snap.energy)
      ..setFloat(7, snap.bass)
      ..setFloat(8, snap.mid)
      ..setFloat(9, snap.treble)
      ..setFloat(10, snap.beat)
      ..setFloat(11, snap.phase)
      ..setFloat(12, snap.bpm)
      ..setFloat(13, snap.onset)
      ..setFloat(14, snap.tierNumber)
      ..setFloat(15, snap.maxRaymarchSteps)
      ..setFloat(16, snap.scale)
      ..setFloat(17, 32.0)
      ..setFloat(18, snap.accentR)
      ..setFloat(19, snap.accentG)
      ..setFloat(20, snap.accentB)
      ..setFloat(21, snap.hasAccent ? 1.0 : 0.0);
    SceneUniforms.bind(shader, snap.uniforms);
    shader.setImageSampler(
      0,
      snap.surfaceImage,
      filterQuality: ui.FilterQuality.none,
    );

    canvas.save();
    canvas.scale(size.width / snap.physWidth, size.height / snap.physHeight);
    canvas.drawRect(
      ui.Rect.fromLTWH(
        0,
        0,
        snap.physWidth.toDouble(),
        snap.physHeight.toDouble(),
      ),
      ui.Paint()
        ..shader = shader
        ..blendMode = ui.BlendMode.src,
    );
    canvas.restore();
  }

  void _uploadIfNew({
    required SceneSpec spec,
    required VisualizerFrameSignal frame,
    required Uint8List? surfaceBytes,
    required TierProfile profile,
    required double aspect,
  }) {
    if (_uploadedFrameIndex == frame.frameIndex &&
        _uploadedSceneId == spec.id) {
      return;
    }
    final hasSurface =
        surfaceBytes != null &&
        frame.surfaceWidth > 0 &&
        frame.surfaceHeight > 0 &&
        surfaceBytes.length == frame.surfaceWidth * frame.surfaceHeight * 4;
    if (!hasSurface) return;

    _uploadedFrameIndex = frame.frameIndex;
    _uploadedSceneId = spec.id;

    final seedNorm = (frame.seed & 0xFFFF) / 65535.0;
    final coreScalars = <double>[
      frame.time,
      frame.dt,
      frame.songTime,
      seedNorm,
      frame.energy,
      frame.bass,
      frame.mid,
      frame.treble,
      frame.beat,
      frame.phase,
      frame.bpm,
      frame.onset,
      frame.songSeed.toDouble(),
      frame.frameIndex.toDouble(),
      frame.firstFrame ? 1.0 : 0.0,
      frame.coversCount.toDouble(),
      frame.quality,
      frame.accentR,
      frame.accentG,
      frame.accentB,
      frame.hasAccent ? 1.0 : 0.0,
      profile.tier.number.toDouble(),
      aspect,
      0.0,
    ];
    _sceneUniforms.write(
      params: frame.params,
      inputs: frame.inputs,
      shot: frame.shot,
      look: frame.look,
      post: frame.post,
      core: coreScalars,
      state: frame.state,
    );

    final uniformsCopy = Float32List.fromList(_sceneUniforms.values);
    if (_uploading) {
      _pendingSurfaceBytes = surfaceBytes;
      _pendingSurfaceWidth = frame.surfaceWidth;
      _pendingSurfaceHeight = frame.surfaceHeight;
      _pendingUniforms = uniformsCopy;
      _pendingSceneId = spec.id;
      return;
    }
    _beginUpload(
      surfaceBytes,
      frame.surfaceWidth,
      frame.surfaceHeight,
      uniformsCopy,
      spec.id,
    );
  }

  void _beginUpload(
    Uint8List surfaceBytes,
    int surfaceWidth,
    int surfaceHeight,
    Float32List uniforms,
    String sceneId,
  ) {
    _uploading = true;
    final generation = _uploadGeneration;
    unawaited(
      _uploadAsync(
        surfaceBytes,
        surfaceWidth,
        surfaceHeight,
        uniforms,
        sceneId,
        generation,
      ),
    );
  }

  static Future<ui.Image> _decodeRgba8(
    Uint8List bytes,
    int width,
    int height,
  ) async {
    ui.ImmutableBuffer? immutable;
    ui.ImageDescriptor? descriptor;
    ui.Codec? codec;
    try {
      immutable = await ui.ImmutableBuffer.fromUint8List(bytes);
      descriptor = ui.ImageDescriptor.raw(
        immutable,
        width: width,
        height: height,
        pixelFormat: ui.PixelFormat.rgba8888,
      );
      codec = await descriptor.instantiateCodec();
      final frame = await codec.getNextFrame();
      return frame.image;
    } finally {
      codec?.dispose();
      descriptor?.dispose();
      immutable?.dispose();
    }
  }

  Future<void> _uploadAsync(
    Uint8List surfaceBytes,
    int surfaceWidth,
    int surfaceHeight,
    Float32List uniforms,
    String sceneId,
    int generation,
  ) async {
    ui.Image? nextSurface;
    try {
      while (nextSurface == null) {
        try {
          nextSurface = await decodeSurface(
            surfaceBytes,
            surfaceWidth,
            surfaceHeight,
          );
        } catch (_) {
          if (_disposed || generation != _uploadGeneration) return;
          _uploadFailures++;
          if (_uploadFailures >= _uploadAttempts) rethrow;
          // A newer picture is tried instead.
          if (_pendingSurfaceBytes != null) return;
        }
      }
      if (_disposed || generation != _uploadGeneration) {
        nextSurface.dispose();
        return;
      }
      final prevSurface = _currentSurface;
      _currentSurface = nextSurface;
      _currentUniforms = uniforms;
      _currentSceneId = sceneId;
      prevSurface?.dispose();
      debugSurfaceUploads++;
      _uploadFailures = 0;
      _setUploadError(null);
    } catch (err) {
      // The last picture may show what is long gone, such as a line of lyrics.
      _dropPicture();
      _setUploadError('Failed to show the picture of $sceneId: $err');
    } finally {
      _uploading = false;
      final pendingBytes = _pendingSurfaceBytes;
      final pendingUniforms = _pendingUniforms;
      final pendingSceneId = _pendingSceneId;
      if (!_disposed &&
          pendingBytes != null &&
          pendingUniforms != null &&
          pendingSceneId != null) {
        final w = _pendingSurfaceWidth;
        final h = _pendingSurfaceHeight;
        _pendingSurfaceBytes = null;
        _pendingSurfaceWidth = 0;
        _pendingSurfaceHeight = 0;
        _pendingUniforms = null;
        _pendingSceneId = null;
        _beginUpload(pendingBytes, w, h, pendingUniforms, pendingSceneId);
      }
    }
  }

  void _setUploadError(String? error) {
    final changed = (error == null) != (_uploadError == null);
    _uploadError = error;
    if (!changed) return;
    if (error != null) warn$(error);
    onUploadErrorChanged?.call();
  }

  Future<void> _ensureProgram() async {
    if (_disposed ||
        _program != null ||
        _programError != null ||
        _loadingProgram) {
      return;
    }
    _loadingProgram = true;
    try {
      final loader = loadProgram ?? ui.FragmentProgram.fromAsset;
      final prog = await loader(
        kPixelSurfaceShaderAsset,
      ).timeout(shaderLoadTimeout);
      if (!_disposed) {
        _program = prog;
      }
    } catch (e) {
      if (!_disposed) {
        final message =
            'Failed to load visualizer shader $kPixelSurfaceShaderAsset: $e';
        _programError = message;
        warn$(message);
        onShaderError?.call(kPixelSurfaceShaderAsset, message);
      }
    } finally {
      _loadingProgram = false;
    }
  }

  /// Invalidates uploaded and queued frame state (for example when switching to
  /// Cover Wall or a native GL scene).
  void clearVisualState() {
    _uploadGeneration++;
    _pendingSurfaceBytes = null;
    _pendingSurfaceWidth = 0;
    _pendingSurfaceHeight = 0;
    _pendingUniforms = null;
    _pendingSceneId = null;
    _dropPicture();
    _uploadedFrameIndex = null;
    _uploadedSceneId = null;
    _uploadError = null;
    _uploadFailures = 0;
  }

  void _dropPicture() {
    _currentSurface?.dispose();
    _currentSurface = null;
    _currentUniforms = null;
    _currentSceneId = null;
    _snapshot?.dispose();
    _snapshot = null;
    _drawnKey = null;
  }

  void dispose() {
    _disposed = true;
    clearVisualState();
    _surfaceShader?.dispose();
    _surfaceShader = null;
    _previewShader?.dispose();
    _previewShader = null;
    _program = null;
    _programError = null;
  }
}
