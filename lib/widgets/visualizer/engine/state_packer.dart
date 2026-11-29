import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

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

/// Encodes per-frame audio spectrum, waveform, music signals, `[[bind]]` inputs,
/// scene params, shot/look/post state, and up to `64,512` CPU state floats into
/// a `256x256` RGBA8 `Float24` texture (`A = 255`, `±9.22e18` dynamic range)
/// uploaded asynchronously via [ui.ImageDescriptor.raw].
class StatePacker {
  StatePacker() : _bytes = Uint8List(kStateByteLength) {
    clearAlpha(_bytes);
  }

  final Uint8List _bytes;
  ui.Image? _currentImage;
  int _activeHeight = 32;
  bool _uploading = false;
  bool _disposed = false;

  /// Latest uploaded `256xH` RGBA8 image ready for `setImageSampler`.
  ui.Image? get image => _currentImage;

  /// Active power-of-two texture height computed from the latest frame's state size.
  int get activeHeight => _activeHeight;

  /// Compute the smallest power-of-two texture height in `{32, 64, 128, 256}`
  /// capable of storing rows `0..3` plus [customStateLen] state floats.
  static int requiredHeightFor(int customStateLen) {
    final rows = kStateDataStartRow + ((customStateLen + kStateTextureWidth - 1) >> 8);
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
    if (!value.isFinite || value.abs() < kFloat24MinNormal) {
      bytes[offset] = 0;
      bytes[offset + 1] = 0;
      bytes[offset + 2] = 0;
      bytes[offset + 3] = 255;
      return;
    }

    final signBit = value < 0 ? 128 : 0;
    final absVal = value.abs();
    var exp = (math.log(absVal) / math.ln2).floor();
    var pow2 = math.pow(2.0, exp).toDouble();
    if (absVal < pow2) {
      exp -= 1;
      pow2 *= 0.5;
    } else if (absVal >= pow2 * 2.0) {
      exp += 1;
      pow2 *= 2.0;
    }

    if (exp < -62) {
      bytes[offset] = 0;
      bytes[offset + 1] = 0;
      bytes[offset + 2] = 0;
      bytes[offset + 3] = 255;
      return;
    }

    int expBiased;
    int q;
    if (exp > 63) {
      expBiased = 126;
      q = 65535;
    } else {
      expBiased = exp + 63;
      final mant = (absVal / pow2) - 1.0;
      q = (mant * 65536.0 + 0.5).floor();
      if (q >= 65536) {
        q = 0;
        expBiased += 1;
        if (expBiased > 126) {
          expBiased = 126;
          q = 65535;
        }
      } else if (q < 0) {
        q = 0;
      }
    }

    bytes[offset] = signBit | expBiased;
    bytes[offset + 1] = (q >> 8) & 0xFF;
    bytes[offset + 2] = q & 0xFF;
    bytes[offset + 3] = 255;
  }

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
  /// - Row 1: `0..31` inputs, `64..79` shot, `80..87` look,
  ///   `88..111` post, `112..143` coreScalars.
  /// - Row 2: `0..127` expanded params (`Color` = 3 floats).
  /// - Rows 4..255: linear scene `state` floats (`0..64,511`).
  void writeFrame({
    required List<double> spectrum,
    required List<double> waveform,
    required List<double> inputs,
    required List<double> params,
    required List<double> shot,
    required List<double> look,
    required List<double> post,
    required List<double> coreScalars,
    List<double> music = const [],
    List<double> customState = const [],
  }) {
    packRow(_bytes, 0, spectrum, startCol: 0, maxCols: 64);
    packRow(_bytes, 0, waveform, startCol: 64, maxCols: 64);
    packRow(_bytes, 0, music, startCol: 128, maxCols: 64);

    packRow(_bytes, 1, inputs, startCol: 0, maxCols: 32);
    packRow(_bytes, 1, shot, startCol: 64, maxCols: 16);
    packRow(_bytes, 1, look, startCol: 80, maxCols: 8);
    packRow(_bytes, 1, post, startCol: 88, maxCols: 24);
    packRow(_bytes, 1, coreScalars, startCol: 112, maxCols: 32);

    packRow(_bytes, 2, params, startCol: 0, maxCols: 128);

    final stateCount = customState.length < kMaxCustomStateFloats
        ? customState.length
        : kMaxCustomStateFloats;
    _activeHeight = requiredHeightFor(stateCount);
    for (var i = 0; i < stateCount; i++) {
      final col = i & 0xFF;
      final row = kStateDataStartRow + (i >> 8);
      packCell(_bytes, col, row, customState[i]);
    }
  }

  /// Kick off an asynchronous RGBA8 texture upload if none is in flight.
  void scheduleUpload(void Function() onUploaded) {
    if (_disposed || _uploading) return;
    _uploading = true;
    final uploadHeight = _activeHeight;
    final byteLen = kStateTextureWidth * uploadHeight * 4;
    final copy = Uint8List.fromList(Uint8List.sublistView(_bytes, 0, byteLen));
    unawaited(_uploadAsync(copy, uploadHeight, onUploaded));
  }

  Future<void> _uploadAsync(
    Uint8List snapshotBytes,
    int uploadHeight,
    void Function() onUploaded,
  ) async {
    ui.ImmutableBuffer? immutable;
    ui.ImageDescriptor? descriptor;
    ui.Codec? codec;
    try {
      immutable = await ui.ImmutableBuffer.fromUint8List(snapshotBytes);
      descriptor = ui.ImageDescriptor.raw(
        immutable,
        width: kStateTextureWidth,
        height: uploadHeight,
        pixelFormat: ui.PixelFormat.rgba8888,
      );
      codec = await descriptor.instantiateCodec();
      final frame = await codec.getNextFrame();
      final next = frame.image;
      if (_disposed) {
        next.dispose();
        return;
      }
      final prev = _currentImage;
      _currentImage = next;
      prev?.dispose();
      onUploaded();
    } finally {
      codec?.dispose();
      descriptor?.dispose();
      immutable?.dispose();
      _uploading = false;
    }
  }

  void dispose() {
    _disposed = true;
    _currentImage?.dispose();
    _currentImage = null;
  }
}
