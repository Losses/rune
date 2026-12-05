import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

/// Decodes incoming [VisualizerCoversSignal] image payloads into an 8x8 RGBA8
/// cover atlas (`1024x1024`) and an optional crisp playing-track cover image for
/// cut-in transitions and `CRT Wall`.
class CoverAtlas {
  static const int gridSide = 8;
  static const int maxCells = gridSide * gridSide; // 64
  static const int cellSize = 128;
  static const int atlasSize = gridSide * cellSize; // 1024

  ui.Image? _atlasImage;
  ui.Image? _playingCoverImage;
  ui.Image? _fallbackPixel;
  int _generation = 0;
  bool _disposed = false;

  ui.Image? get atlasImage => _atlasImage;
  ui.Image? get playingCoverImage => _playingCoverImage;
  ui.Image? get fallbackPixel => _fallbackPixel;

  /// Ensure a valid 1x1 opaque black RGBA8 image exists for fallback bindings.
  Future<ui.Image> ensureFallbackPixel() async {
    final existing = _fallbackPixel;
    if (existing != null) return existing;

    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawRect(
      const ui.Rect.fromLTWH(0, 0, 1, 1),
      ui.Paint()..color = const ui.Color(0xFF000000),
    );
    final picture = recorder.endRecording();
    try {
      final img = picture.toImageSync(1, 1);
      if (_disposed) {
        img.dispose();
        throw StateError('CoverAtlas disposed');
      }
      _fallbackPixel = img;
      return img;
    } finally {
      picture.dispose();
    }
  }

  /// Update the cover images from encoded PNG/JPEG buffers.
  Future<void> update({
    required Uint8List? playingCoverBytes,
    required Uint8List coverBytes,
    required List<int> coverLengths,
    void Function()? onReady,
  }) async {
    if (_disposed) return;
    final gen = ++_generation;

    final slices = <Uint8List>[];
    var offset = 0;
    for (final len in coverLengths) {
      if (len <= 0 || offset + len > coverBytes.length) break;
      if (slices.length >= maxCells - 1) break;
      slices.add(Uint8List.sublistView(coverBytes, offset, offset + len));
      offset += len;
    }

    final ui.Image? decodedPlaying = playingCoverBytes != null &&
            playingCoverBytes.isNotEmpty
        ? await _decodeImage(playingCoverBytes, targetWidth: 256)
        : null;
    if (_disposed || gen != _generation) {
      decodedPlaying?.dispose();
      return;
    }

    final decodedCells = <ui.Image>[];
    for (final slice in slices) {
      if (_disposed || gen != _generation) {
        decodedPlaying?.dispose();
        for (final c in decodedCells) {
          c.dispose();
        }
        return;
      }
      final img = await _decodeImage(slice, targetWidth: cellSize);
      if (img != null) decodedCells.add(img);
    }

    if (_disposed || gen != _generation) {
      decodedPlaying?.dispose();
      for (final c in decodedCells) {
        c.dispose();
      }
      return;
    }

    final ui.Image? nextAtlas =
        (decodedPlaying == null && decodedCells.isEmpty)
            ? null
            : _buildAtlas(decodedPlaying, decodedCells);
    for (final c in decodedCells) {
      c.dispose();
    }

    if (_disposed || gen != _generation) {
      decodedPlaying?.dispose();
      nextAtlas?.dispose();
      return;
    }

    final oldPlaying = _playingCoverImage;
    _playingCoverImage = decodedPlaying;
    oldPlaying?.dispose();

    final oldAtlas = _atlasImage;
    _atlasImage = nextAtlas;
    oldAtlas?.dispose();

    onReady?.call();
  }

  Future<ui.Image?> _decodeImage(
    Uint8List bytes, {
    required int targetWidth,
  }) async {
    ui.Codec? codec;
    try {
      codec = await ui.instantiateImageCodec(
        bytes,
        targetWidth: targetWidth,
        targetHeight: targetWidth,
      );
      final frame = await codec.getNextFrame();
      return frame.image;
    } catch (_) {
      return null;
    } finally {
      codec?.dispose();
    }
  }

  ui.Image _buildAtlas(ui.Image? playingCell, List<ui.Image> randomCells) {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    final paint = ui.Paint()..filterQuality = ui.FilterQuality.medium;

    void drawSlot(int slot, ui.Image image) {
      final gx = slot % gridSide;
      final gy = slot ~/ gridSide;
      final src = ui.Rect.fromLTWH(
        0,
        0,
        image.width.toDouble(),
        image.height.toDouble(),
      );
      final dst = ui.Rect.fromLTWH(
        (gx * cellSize).toDouble(),
        (gy * cellSize).toDouble(),
        cellSize.toDouble(),
        cellSize.toDouble(),
      );
      canvas.drawImageRect(image, src, dst, paint);
    }

    if (playingCell != null) {
      drawSlot(0, playingCell);
    }
    for (var i = 0; i < randomCells.length && i + 1 < maxCells; i++) {
      drawSlot(i + 1, randomCells[i]);
    }
    final picture = recorder.endRecording();
    try {
      return picture.toImageSync(atlasSize, atlasSize);
    } finally {
      picture.dispose();
    }
  }

  void clear() {
    _generation++;
    _playingCoverImage?.dispose();
    _playingCoverImage = null;
    _atlasImage?.dispose();
    _atlasImage = null;
  }

  void dispose() {
    _disposed = true;
    clear();
    _fallbackPixel?.dispose();
    _fallbackPixel = null;
  }
}
