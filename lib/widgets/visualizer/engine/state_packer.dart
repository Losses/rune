import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show visibleForTesting;

/// Width and height of the RGBA8 state texture (`>= 128` to avoid Skia/ANGLE
/// tiny raw-texture bugs). Holds up to `256 * 256` `Float24` values.
const int kStateTextureWidth = 256;
const int kStateTextureHeight = 256;
const int kStateByteLength = kStateTextureWidth * kStateTextureHeight * 4;

/// First texture row reserved for per-frame `state` floats (`rows 4..255`).
const int kStateDataStartRow = 4;

/// Maximum number of CPU `state` floats addressable (`252 * 256 = 64,512`).
const int kMaxCustomStateFloats =
    (kStateTextureHeight - kStateDataStartRow) * kStateTextureWidth;

/// Minimum positive magnitude representable in custom `Float24` (`2^-62`).
const double kFloat24MinNormal = 2.1684043449710089e-19; // 2^-62

/// Encodes per-frame audio spectrum, waveform, music signals, and up to
/// `64,512` CPU state floats into a `256x256` RGBA8 `Float24` texture
/// (`A = 255`, `±9.22e18` dynamic range) uploaded asynchronously via
/// [ui.ImageDescriptor.raw]. Shaders read it for lookups whose index comes from
/// data; per-frame params, inputs, shot, look, post, core scalars, and the
/// leading state floats reach them as uniforms (`SceneUniforms`).
class StatePacker {
  StatePacker() : _bytes = Uint8List(kStateByteLength) {
    clearAlpha(_bytes);
  }

  final Uint8List _bytes;
  ui.Image? _currentImage;
  ui.Image? _currentSurface;
  int _activeHeight = 32;
  int _lastCustomStateLen = 0;
  int _uploadGeneration = 0;
  bool _uploading = false;
  bool _disposed = false;

  /// The latest frame written while an upload was in flight, kept so it
  /// uploads the moment that one lands instead of being dropped until the
  /// next frame signal. Only the newest is kept: frames written between two
  /// uploads coalesce into it.
  Uint8List? _pendingBytes;
  Float32List? _pendingUniforms;
  String? _pendingSceneId;
  int _pendingHeight = 0;
  Uint8List? _pendingSurfaceBytes;
  int _pendingSurfaceWidth = 0;
  int _pendingSurfaceHeight = 0;
  void Function()? _pendingOnUploaded;

  /// Latest uploaded `256xH` RGBA8 image ready for `setImageSampler`.
  ui.Image? get image => _currentImage;

  /// Latest uploaded CPU-rasterized surface paired atomically with [image] and
  /// [uniforms], or `null` when the active scene emits no CPU surface.
  ui.Image? get surfaceImage => _currentSurface;

  /// The scene uniform block (`SceneUniforms.values`) of the frame whose
  /// state [image] holds. The image reaches the GPU a frame or more after its
  /// frame was written, so a shader must take its uniforms from here: the
  /// latest frame's uniforms with an older frame's texture put, for one frame
  /// after a camera cut, a new camera over old tile lists and object rows.
  Float32List? get uniforms => _currentUniforms;
  Float32List? _currentUniforms;

  /// The identifier of the scene whose uploaded frame [image], [surfaceImage],
  /// and [uniforms] currently hold, promoted atomically with them.
  String? get sceneId => _currentSceneId;
  String? _currentSceneId;

  /// Active power-of-two texture height computed from the latest frame's state size.
  int get activeHeight => _activeHeight;

  /// For tests: frames packed by [writeFrame], and state textures and CPU
  /// surfaces that reached the GPU. A scene no active pass reads `uState` for
  /// must leave the first two at zero while its surfaces still upload.
  @visibleForTesting
  int debugFramesWritten = 0;
  @visibleForTesting
  int debugStateUploads = 0;
  @visibleForTesting
  int debugSurfaceUploads = 0;

  /// Compute the smallest power-of-two texture height in `{32, 64, 128, 256}`
  /// capable of storing rows `0..3` plus [customStateLen] state floats.
  static int requiredHeightFor(int customStateLen) {
    final rows =
        kStateDataStartRow + ((customStateLen + kStateTextureWidth - 1) >> 8);
    if (rows <= 32) return 32;
    if (rows <= 64) return 64;
    if (rows <= 128) return 128;
    return kStateTextureHeight;
  }

  /// Fill alpha channel of every pixel with `255` so Skia does not premultiply
  /// away RGB data.
  static void clearAlpha(Uint8List bytes) {
    for (var i = 3; i < bytes.length; i += 4) {
      bytes[i] = 255;
    }
  }

  /// Write a single scalar [value] into cell `(col, row)` of [bytes] using
  /// custom `Float24` encoding (`R = sign(1) | biasedExp(7)`, `G:B = 16-bit
  /// normalized mantissa`, `A = 255`).
  static void packCell(Uint8List bytes, int col, int row, double value) {
    if (col < 0 ||
        col >= kStateTextureWidth ||
        row < 0 ||
        row >= kStateTextureHeight) {
      return;
    }
    final offset = (row * kStateTextureWidth + col) * 4;
    // The exponent and the top of the mantissa come straight from the
    // double's bits: the same rounding as `floor(mantissa * 65536 + 0.5)`
    // without a log and a pow per value, which the visualizer pays for every
    // state float every frame.
    _bits.setFloat64(0, value, Endian.big);
    final hi = _bits.getUint32(0, Endian.big);
    final lo = _bits.getUint32(4, Endian.big);
    final exp = ((hi >> 20) & 0x7FF) - 1023;
    // Zero, subnormals, NaN and infinity (exponent field 0 or 0x7FF) and
    // magnitudes below 2^-62 all land here.
    if (exp < -62 || exp > 1023) {
      bytes[offset] = 0;
      bytes[offset + 1] = 0;
      bytes[offset + 2] = 0;
      bytes[offset + 3] = 255;
      return;
    }
    final signBit = (hi >> 31) << 7;
    int expBiased;
    int q;
    if (exp > 63) {
      expBiased = 126;
      q = 65535;
    } else {
      expBiased = exp + 63;
      // The 52-bit mantissa rounded half up to 16 bits.
      q = ((((hi & 0xFFFFF) << 32) | lo) + (1 << 35)) >> 36;
      if (q >= 65536) {
        q = 0;
        expBiased += 1;
        if (expBiased > 126) {
          expBiased = 126;
          q = 65535;
        }
      }
    }

    bytes[offset] = signBit | expBiased;
    bytes[offset + 1] = (q >> 8) & 0xFF;
    bytes[offset + 2] = q & 0xFF;
    bytes[offset + 3] = 255;
  }

  static final ByteData _bits = ByteData(8);

  /// Decode cell `(col, row)` back to floating-point value (matches GLSL
  /// `rvUnpackFloat24` in `prelude.glsl`).
  static double unpackCell(Uint8List bytes, int col, int row) {
    final offset = (row * kStateTextureWidth + col) * 4;
    final r = bytes[offset];
    final g = bytes[offset + 1];
    final b = bytes[offset + 2];
    final sign = (r & 128) != 0 ? -1.0 : 1.0;
    final expBiased = r & 127;
    if (expBiased == 0) return 0.0;
    final exp = expBiased - 63;
    final mant = ((g << 8) | b) / 65536.0;
    return sign * (1.0 + mant) * math.pow(2.0, exp).toDouble();
  }

  static void packRow(
    Uint8List bytes,
    int row,
    List<double> values, {
    int startCol = 0,
    int maxCols = kStateTextureWidth,
  }) {
    final count = values.length < maxCols ? values.length : maxCols;
    for (var i = 0; i < count; i++) {
      packCell(bytes, startCol + i, row, values[i]);
    }
    for (var i = count; i < maxCols; i++) {
      packCell(bytes, startCol + i, row, 0.0);
    }
  }

  /// Populate CPU staging bytes for the current frame.
  ///
  /// Layout in the `256x256` texture:
  /// - Row 0: `0..63` spectrum, `64..127` waveform, `128..191` `music` (58 floats).
  /// - Rows 1..3: unused.
  /// - Rows 4..255: linear scene `state` floats (`0..64,511`).
  void writeFrame({
    required List<double> spectrum,
    required List<double> waveform,
    List<double> music = const [],
    List<double> customState = const [],
  }) {
    debugFramesWritten++;
    packRow(_bytes, 0, spectrum, startCol: 0, maxCols: 64);
    packRow(_bytes, 0, waveform, startCol: 64, maxCols: 64);
    packRow(_bytes, 0, music, startCol: 128, maxCols: 64);

    final stateCount = customState.length < kMaxCustomStateFloats
        ? customState.length
        : kMaxCustomStateFloats;
    _activeHeight = requiredHeightFor(stateCount);
    for (var i = 0; i < stateCount; i++) {
      final col = i & 0xFF;
      final row = kStateDataStartRow + (i >> 8);
      packCell(_bytes, col, row, customState[i]);
    }
    // Zero any trailing custom-state floats written by a longer previous scene
    // or frame so stale data cannot leak into the uploaded texture.
    for (var i = stateCount; i < _lastCustomStateLen; i++) {
      final col = i & 0xFF;
      final row = kStateDataStartRow + (i >> 8);
      packCell(_bytes, col, row, 0.0);
    }
    _lastCustomStateLen = stateCount;
  }

  /// Kick off an asynchronous RGBA8 texture upload carrying a copy of the
  /// frame's scene [uniforms] that becomes [uniforms] together with the image.
  /// While an upload is in flight the frame is kept as pending (replacing any
  /// older pending one) and uploads as soon as that one lands, so a frame is
  /// never silently dropped to a stale texture.
  void scheduleUpload(
    void Function() onUploaded, {
    required Float32List uniforms,
    required String sceneId,
    Uint8List? surfaceBytes,
    int surfaceWidth = 0,
    int surfaceHeight = 0,
  }) {
    if (_disposed) return;
    final uploadHeight = _activeHeight;
    final byteLen = kStateTextureWidth * uploadHeight * 4;
    final copy = Uint8List.fromList(Uint8List.sublistView(_bytes, 0, byteLen));
    _schedule(
      copy,
      uploadHeight,
      uniforms,
      sceneId,
      surfaceBytes,
      surfaceWidth,
      surfaceHeight,
      onUploaded,
    );
  }

  /// Like [scheduleUpload] for a scene no active pass reads `uState` for:
  /// no state texture is decoded or uploaded, and [image] becomes null when
  /// this upload lands. The uniforms still become [uniforms] in the same
  /// instant as [surfaceImage], so a surface never draws with another frame's
  /// uniforms.
  void scheduleSurfaceUpload(
    void Function() onUploaded, {
    required Float32List uniforms,
    required String sceneId,
    Uint8List? surfaceBytes,
    int surfaceWidth = 0,
    int surfaceHeight = 0,
  }) {
    if (_disposed) return;
    _schedule(
      null,
      0,
      uniforms,
      sceneId,
      surfaceBytes,
      surfaceWidth,
      surfaceHeight,
      onUploaded,
    );
  }

  void _schedule(
    Uint8List? stateBytes,
    int stateHeight,
    Float32List uniforms,
    String sceneId,
    Uint8List? surfaceBytes,
    int surfaceWidth,
    int surfaceHeight,
    void Function() onUploaded,
  ) {
    final uniformsCopy = Float32List.fromList(uniforms);
    final hasSurface =
        surfaceBytes != null &&
        surfaceWidth > 0 &&
        surfaceHeight > 0 &&
        surfaceBytes.length == surfaceWidth * surfaceHeight * 4;
    final surfacePayload = hasSurface ? surfaceBytes : null;
    final sW = hasSurface ? surfaceWidth : 0;
    final sH = hasSurface ? surfaceHeight : 0;
    if (_uploading) {
      _pendingBytes = stateBytes;
      _pendingUniforms = uniformsCopy;
      _pendingSceneId = sceneId;
      _pendingHeight = stateHeight;
      _pendingSurfaceBytes = surfacePayload;
      _pendingSurfaceWidth = sW;
      _pendingSurfaceHeight = sH;
      _pendingOnUploaded = onUploaded;
      return;
    }
    _beginUpload(
      stateBytes,
      uniformsCopy,
      sceneId,
      stateHeight,
      surfacePayload,
      sW,
      sH,
      onUploaded,
    );
  }

  void _beginUpload(
    Uint8List? bytes,
    Float32List uniforms,
    String sceneId,
    int height,
    Uint8List? surfaceBytes,
    int surfaceWidth,
    int surfaceHeight,
    void Function() onUploaded,
  ) {
    _uploading = true;
    final generation = _uploadGeneration;
    unawaited(
      _uploadAsync(
        bytes,
        uniforms,
        sceneId,
        generation,
        height,
        surfaceBytes,
        surfaceWidth,
        surfaceHeight,
        onUploaded,
      ),
    );
  }

  static Future<ui.Image> _decodeRgba8(Uint8List bytes, int width, int height) async {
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
    Uint8List? snapshotBytes,
    Float32List snapshotUniforms,
    String snapshotSceneId,
    int generation,
    int uploadHeight,
    Uint8List? surfaceBytes,
    int surfaceWidth,
    int surfaceHeight,
    void Function() onUploaded,
  ) async {
    ui.Image? nextState;
    ui.Image? nextSurface;
    try {
      if (snapshotBytes != null &&
          surfaceBytes != null &&
          surfaceWidth > 0 &&
          surfaceHeight > 0) {
        final images = await Future.wait([
          _decodeRgba8(snapshotBytes, kStateTextureWidth, uploadHeight),
          _decodeRgba8(surfaceBytes, surfaceWidth, surfaceHeight),
        ]);
        nextState = images[0];
        nextSurface = images[1];
      } else if (snapshotBytes != null) {
        nextState = await _decodeRgba8(
          snapshotBytes,
          kStateTextureWidth,
          uploadHeight,
        );
      } else if (surfaceBytes != null && surfaceWidth > 0 && surfaceHeight > 0) {
        nextSurface = await _decodeRgba8(surfaceBytes, surfaceWidth, surfaceHeight);
      }
      if (_disposed || generation != _uploadGeneration) {
        nextState?.dispose();
        nextSurface?.dispose();
        return;
      }
      final prevState = _currentImage;
      final prevSurface = _currentSurface;
      _currentImage = nextState;
      _currentSurface = nextSurface;
      _currentUniforms = snapshotUniforms;
      _currentSceneId = snapshotSceneId;
      prevState?.dispose();
      prevSurface?.dispose();
      if (nextState != null) debugStateUploads++;
      if (nextSurface != null) debugSurfaceUploads++;
      onUploaded();
    } finally {
      _uploading = false;
      final pendingBytes = _pendingBytes;
      final pendingUniforms = _pendingUniforms;
      final pendingSceneId = _pendingSceneId;
      if (!_disposed && pendingUniforms != null && pendingSceneId != null) {
        final height = _pendingHeight;
        final pendingSurf = _pendingSurfaceBytes;
        final pendingSW = _pendingSurfaceWidth;
        final pendingSH = _pendingSurfaceHeight;
        final onPending = _pendingOnUploaded ?? () {};
        _pendingBytes = null;
        _pendingUniforms = null;
        _pendingSceneId = null;
        _pendingSurfaceBytes = null;
        _pendingSurfaceWidth = 0;
        _pendingSurfaceHeight = 0;
        _pendingOnUploaded = null;
        _beginUpload(
          pendingBytes,
          pendingUniforms,
          pendingSceneId,
          height,
          pendingSurf,
          pendingSW,
          pendingSH,
          onPending,
        );
      }
    }
  }

  /// Invalidates uploaded and queued frame state (for example when hiding into
  /// Cover Wall) so returning to the same scene waits for a fresh upload
  /// instead of displaying a stale pre-Cover-Wall frame.
  void clearVisualState() {
    _uploadGeneration++;
    _pendingBytes = null;
    _pendingUniforms = null;
    _pendingSceneId = null;
    _pendingSurfaceBytes = null;
    _pendingSurfaceWidth = 0;
    _pendingSurfaceHeight = 0;
    _pendingOnUploaded = null;
    _currentImage?.dispose();
    _currentImage = null;
    _currentSurface?.dispose();
    _currentSurface = null;
    _currentUniforms = null;
    _currentSceneId = null;
  }

  void dispose() {
    _disposed = true;
    clearVisualState();
  }
}
