import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/tile/fancy_cover_config.dart';
import 'package:rune/widgets/tile/fancy_cover_painter.dart';

void _paintOnce(FancyCoverPainter painter, Size size) {
  final recorder = ui.PictureRecorder();
  final canvas = ui.Canvas(recorder);
  painter.paint(canvas, size);
  recorder.endRecording().dispose();
}

FancyCoverConfig _sampleConfig({double fontSize = 24}) {
  return FancyCoverConfig(
    fontSize: fontSize,
    fontWeight: FontWeight.w600,
    position: const Offset(0.5, 0.5),
    textBoxWidth: 0.8,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  tearDown(FancyCoverPainter.clearTextPainterCache);

  group('FancyCoverPainter TextPainter LRU cache', () {
    test('reuses cached TextPainter across identical paint calls', () {
      FancyCoverPainter.clearTextPainterCache();
      expect(FancyCoverPainter.cachedTextPainterCount, 0);

      final config = _sampleConfig();
      final painterA = FancyCoverPainter(
        texts: const ['Atlas'],
        configs: [config],
        color: Colors.white,
      );
      final painterB = FancyCoverPainter(
        texts: const ['Atlas'],
        configs: [config],
        color: Colors.white,
      );

      _paintOnce(painterA, const Size(120, 120));
      expect(FancyCoverPainter.cachedTextPainterCount, 1);

      _paintOnce(painterB, const Size(120, 120));
      expect(FancyCoverPainter.cachedTextPainterCount, 1);

      // Different size invalidates the scaled layout key.
      _paintOnce(painterB, const Size(240, 240));
      expect(FancyCoverPainter.cachedTextPainterCount, 2);

      // Different color creates a distinct cache entry.
      final painterC = FancyCoverPainter(
        texts: const ['Atlas'],
        configs: [config],
        color: Colors.black,
      );
      _paintOnce(painterC, const Size(120, 120));
      expect(FancyCoverPainter.cachedTextPainterCount, 3);
    });

    test('caps cache at maxCachedTextPainters via LRU eviction', () {
      FancyCoverPainter.clearTextPainterCache();
      final config = _sampleConfig();
      const total = FancyCoverPainter.maxCachedTextPainters + 25;

      for (var i = 0; i < total; i++) {
        final painter = FancyCoverPainter(
          texts: ['Track $i'],
          configs: [config],
          color: Colors.white,
        );
        _paintOnce(painter, const Size(120, 120));
      }

      expect(
        FancyCoverPainter.cachedTextPainterCount,
        FancyCoverPainter.maxCachedTextPainters,
      );
    });
  });
}
