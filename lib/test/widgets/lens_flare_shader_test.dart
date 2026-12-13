import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

const _bounds = Rect.fromLTWH(0, 0, 3, 3);

Future<ui.Image> _rasterize(void Function(Canvas) draw) async {
  final recorder = ui.PictureRecorder();
  draw(Canvas(recorder));
  final picture = recorder.endRecording();
  try {
    return await picture.toImage(3, 3);
  } finally {
    picture.dispose();
  }
}

Future<List<int>> _centerPixel(
  ui.FragmentShader shader,
  Color? backgroundColor,
  double flareOpacity, {
  int paintAlpha = 255,
}) async {
  shader
    ..setFloat(0, _bounds.width)
    ..setFloat(1, _bounds.height)
    ..setFloat(2, flareOpacity)
    ..setFloat(3, _bounds.center.dx)
    ..setFloat(4, _bounds.center.dy);
  final image = await _rasterize((canvas) {
    if (backgroundColor != null) {
      canvas.drawColor(backgroundColor, BlendMode.src);
    }
    canvas.drawRect(
      _bounds,
      Paint()
        ..shader = shader
        ..color = Color.fromARGB(paintAlpha, 255, 255, 255)
        ..blendMode = backgroundColor == null ? BlendMode.src : BlendMode.plus,
    );
  });
  try {
    final bytes = (await image.toByteData())!;
    return bytes.buffer.asUint8List(4 * 4, 4);
  } finally {
    image.dispose();
  }
}

void main() {
  testWidgets('centered branding flare draws normalized premultiplied colors', (
    tester,
  ) async {
    await tester.runAsync(() async {
      final program = await ui.FragmentProgram.fromAsset(
        'lib/shaders/lens_flare.frag',
      );
      final shader = program.fragmentShader();
      try {
        for (final (bg, original) in [
          (null, [0, 0, 0, 0]),
          (const Color(0xFF102030), [16, 32, 48, 255]),
        ]) {
          expect(await _centerPixel(shader, bg, 0), original);
          for (final flareOpacity in [1.0, 0.25]) {
            final pixel = await _centerPixel(
              shader,
              bg,
              flareOpacity,
              paintAlpha: bg == null ? 128 : 255,
            );
            final alpha = pixel[3];
            final maxAlpha = bg == null ? 128 : 255;
            final reason = 'bg $original, flare $flareOpacity: $pixel';
            expect(alpha, inInclusiveRange(1, maxAlpha), reason: reason);
            for (final channel in pixel.take(3)) {
              expect(channel, inInclusiveRange(0, alpha), reason: reason);
            }
            expect(pixel[0], greaterThan(original[0]), reason: reason);
            if (bg != null || flareOpacity == 1.0) {
              expect(alpha, maxAlpha, reason: reason);
            } else {
              // The center alpha is about 1.507 before flare and paint opacity.
              expect(alpha, closeTo(48, 2), reason: reason);
            }
          }
        }
      } finally {
        shader.dispose();
      }
    });
  });
}
