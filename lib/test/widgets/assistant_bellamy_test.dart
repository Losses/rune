import 'dart:typed_data';
import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/assistant/assistant_bellamy.dart';
import 'package:rune/widgets/assistant/assistant_cast.dart';
import 'package:rune/widgets/assistant/assistant_renderer.dart';

/// Builds a minimal packed sheep block buffer for silhouette shader tests
/// (wool colour, body/head offset, and identity ear rotation).
Float32List _minimalSheepBlocks({double hx = 0, double hy = 0}) {
  final blocks = Float32List(kBellamySheepBlockFloats);
  // BLK_CLOCK = 1: lane 1 is the wool RGB colour.
  blocks[1 * 4 + 1] = 0xfffaeb.toDouble();
  // BLK_SHEEP = 2: (x, y, hx, hy).
  blocks[2 * 4 + 2] = hx;
  blocks[2 * 4 + 3] = hy;
  // BLK_EARS = 4: (cos(r), sin(r), cos(l), sin(l)) = (1, 0, 1, 0).
  blocks[4 * 4 + 0] = 1.0;
  blocks[4 * 4 + 2] = 1.0;
  return blocks;
}

void main() {
  group('shader block interpolation', () {
    test('interpolates lanes within their jump threshold and snaps others', () {
      final a = [0.0, 0.0, 10.0, 100.0];
      final b = [10.0, 50.0, 20.0, 200.0];
      final jumps = [24.0, 24.0, 0.0, double.infinity];

      final mid = lerpShaderBlocks(a, b, jumps, 0.5);
      // Delta 10 <= 24: slides smoothly.
      expect(mid[0], closeTo(5.0, 1e-6));
      // Delta 50 > 24: snaps directly to target.
      expect(mid[1], closeTo(50.0, 1e-6));
      // Jump 0: discrete lane snaps directly.
      expect(mid[2], closeTo(20.0, 1e-6));
      // Infinite jump: slides smoothly regardless of delta.
      expect(mid[3], closeTo(150.0, 1e-6));

      final end = lerpShaderBlocks(a, b, jumps, 1.0);
      expect(end, [10.0, 50.0, 20.0, 200.0]);
    });

    test('snaps to b when previous frame length differs', () {
      final out = lerpShaderBlocks(const [], [1.0, 2.0], [24.0, 24.0], 0.5);
      expect(out, [1.0, 2.0]);
    });
  });

  group('skins', () {
    test('the skin list carries the scene\'s eight outfits', () {
      expect(kBellamySkins.map((skin) => skin.name), [
        'Classic',
        'Pink bow',
        'Top hat',
        'Pink with sunglasses',
        'Red cap',
        'Peace badge',
        'Punk',
        'Cowboy',
      ]);
      expect(kBellamySkins.map((skin) => skin.id), [0, 1, 2, 3, 4, 5, 6, 7]);
    });

    test('an unknown name falls back to the classic skin', () {
      expect(kBellamyCharacter.skinNamed('Retired').name, kBellamyClassicSkin.name);
      expect(kBellamyCharacter.skinNamed(null).name, kBellamyClassicSkin.name);
      expect(kBellamyCharacter.skinNamed('Cocoa').name, kBellamyClassicSkin.name);
      expect(kBellamyCharacter.skinNamed('Punk').id, 6);
    });
  });

  group('bellamy silhouette input', () {
    test('the canvas reaches as far as the sheep can', () {
      // The head reaches 68 left of the body and the tail 46 right; a bounce
      // lifts 52 and a sleep lies 68 below. The canvas must hold all of it.
      expect(kBellamyCanvasWidth / 2, greaterThanOrEqualTo(68));
      expect(kBellamyCanvasWidth / 2, greaterThanOrEqualTo(46));
      expect(kBellamyCanvasHeight / 2, greaterThanOrEqualTo(68));
      expect(kBellamyCanvasHeight / 2, greaterThanOrEqualTo(52));
    });

    test('the input runs hug the sheep and leave the corners free', () async {
      TestWidgetsFlutterBinding.ensureInitialized();
      final blocks = _minimalSheepBlocks();
      const canvas = Rect.fromLTWH(0, 0, 220, 220);
      final runs = await bellamySheepInputRects(blocks, canvas);
      expect(runs, isNotEmpty);
      bool covered(double x, double y) => runs.any(
        (r) => r.contains(Offset(x, y)),
      );
      // Body centre and head take the pointer; the empty corners do not.
      expect(covered(110, 110), isTrue);
      expect(covered(110 - 35 * (220 / 140), 110), isTrue);
      expect(covered(4, 4), isFalse);
      expect(covered(216, 4), isFalse);
      expect(covered(216, 216), isFalse);
      // A right-facing sheep mirrors its silhouette.
      final flipped = await bellamySheepInputRects(
        blocks,
        canvas,
        mirrored: true,
      );
      final headX = 110 - 35 * (220 / 140);
      expect(flipped.any((r) => r.contains(Offset(220 - headX, 110))), isTrue);
    });

    test(
      'head circle keeps the right ear unclipped past the tail edge',
      () async {
        TestWidgetsFlutterBinding.ensureInitialized();
        // At the rightmost point of HeadCircle, hx = 70 puts headX at +35 and
        // the right ear around +50.8 (past the body's +46 right bound).
        final blocks = _minimalSheepBlocks(hx: 70);
        const canvas = Rect.fromLTWH(0, 0, 220, 220);
        final runs = await bellamySheepInputRects(blocks, canvas);
        final scale = 220 / kBellamyCanvasWidth;
        final rightEarCenter = Offset(110 + 51 * scale, 110 - 3.5 * scale);
        expect(runs.any((r) => r.contains(rightEarCenter)), isTrue);
      },
    );
  });
}
