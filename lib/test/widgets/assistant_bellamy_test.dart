import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/widgets/assistant/assistant_bellamy.dart';

CharacterFrameSignal _pose({
  double x = 0,
  double y = 0,
  double hx = 0,
  double hy = 0,
  int flags = 0,
  int spin = 0,
  List<double> ears = const [0, 0],
  int facing = -1,
}) => CharacterFrameSignal(
  character: 'Bellamy',
  x: x,
  y: y,
  hx: hx,
  hy: hy,
  flags: flags,
  ears: ears,
  spin: spin,
  left: 0,
  top: 0,
  facing: facing,
  state: CharacterState.idle,
  visible: true,
  idleOn: true,
);

double _at(List<double> blocks, int block, int lane) =>
    blocks[block * 4 + lane];

void main() {
  group('bellamy sheep blocks', () {
    test('a standing pose plants the feet on the ground', () {
      final blocks = bellamySheepBlocks(_pose());
      const stand = [-17.0, -10.0, 15.0, 8.0];
      for (var leg = 0; leg < 4; leg++) {
        expect(_at(blocks, 9, leg), 35.0);
        expect(_at(blocks, 5 + leg, 3), stand[leg]);
        expect(_at(blocks, 5 + leg, 2), 25.0);
      }
      expect(_at(blocks, 2, 0), 0);
      expect(_at(blocks, 2, 1), 0);
    });

    test('a bounce in the air hangs the legs under the body', () {
      final blocks = bellamySheepBlocks(_pose(y: -8));
      for (var leg = 0; leg < 4; leg++) {
        expect(_at(blocks, 9, leg), 27.0);
        expect(_at(blocks, 5 + leg, 1), _at(blocks, 5 + leg, 0));
        expect(_at(blocks, 5 + leg, 3), _at(blocks, 5 + leg, 0));
      }
    });

    test('a kick flag kicks that leg out', () {
      final blocks = bellamySheepBlocks(_pose(flags: 512));
      expect(_at(blocks, 9, 0), 30.0);
      expect(_at(blocks, 5, 1), _at(blocks, 5, 0) - 8);
      expect(_at(blocks, 9, 1), 35.0);
    });

    test('the wool carries 21 puffs and the spin turns them', () {
      final still = bellamySheepBlocks(_pose());
      final spun = bellamySheepBlocks(_pose(spin: 128));
      var moved = 0;
      for (var i = 0; i < 21; i++) {
        expect(_at(still, 10 + i, 3), 5.0);
        if (_at(still, 10 + i, 0) != _at(spun, 10 + i, 0) ||
            _at(still, 10 + i, 1) != _at(spun, 10 + i, 1)) {
          moved++;
        }
      }
      expect(moved, 21);
      // A whole turn lands the puffs where they started.
      final turned = bellamySheepBlocks(_pose(spin: 512));
      for (var i = 0; i < 21; i++) {
        expect(_at(turned, 10 + i, 0), _at(still, 10 + i, 0));
        expect(_at(turned, 10 + i, 1), _at(still, 10 + i, 1));
      }
    });

    test('open eyes draw a white, a lid and a pupil each', () {
      final blocks = bellamySheepBlocks(_pose());
      for (var eye = 0; eye < 2; eye++) {
        // The white and the pupil are circles (code 33), the lid a segment (34).
        for (final (part, code) in [(0, 33.0), (1, 34.0), (2, 33.0)]) {
          final at = 32 + 2 * (eye * 3 + part) + 1;
          expect(_at(blocks, at, 2), code);
        }
      }
      // The marks the classic outfit does not use stay off.
      for (var i = 6; i < 16; i++) {
        expect(_at(blocks, 32 + 2 * i + 1, 2), 0.0);
        expect(_at(blocks, 32 + 2 * i + 1, 0), -1.0);
      }
      expect(_at(blocks, 31, 0), lessThan(_at(blocks, 31, 2)));
      expect(_at(blocks, 31, 1), lessThan(_at(blocks, 31, 3)));
    });

    test('a shut eye shows none of its three marks', () {
      final blocks = bellamySheepBlocks(_pose(flags: 1));
      for (var part = 0; part < 3; part++) {
        expect(_at(blocks, 32 + 2 * part + 1, 2), 0.0);
      }
      expect(_at(blocks, 32 + 2 * 3 + 1, 2), 33.0);
    });

    test('a wide eye opens bigger and drops its lid', () {
      final blocks = bellamySheepBlocks(_pose(flags: 4));
      expect(_at(blocks, 33, 0), 8.5);
      expect(_at(blocks, 35, 2), 0.0);
      expect(_at(blocks, 37, 2), 33.0);
    });

    test('the face carries the tongue and the grin flags', () {
      final tongue = bellamySheepBlocks(_pose(flags: 16));
      expect(_at(tongue, 3, 0), 1.0);
      expect(_at(tongue, 3, 1), 0.0);
      final grin = bellamySheepBlocks(_pose(flags: 256));
      expect(_at(grin, 3, 0), 0.0);
      expect(_at(grin, 3, 1), 1.0);
    });

    test('the ears turn into the cosines and sines the shader turns by', () {
      final blocks = bellamySheepBlocks(_pose(ears: [0.3, -0.2]));
      expect(_at(blocks, 4, 0), closeTo(0.955336, 1e-6));
      expect(_at(blocks, 4, 1), closeTo(0.295520, 1e-6));
      expect(_at(blocks, 4, 2), closeTo(0.980067, 1e-6));
      expect(_at(blocks, 4, 3), closeTo(-0.198669, 1e-6));
    });

    test('the head offsets reach the sheep and the eyes', () {
      final blocks = bellamySheepBlocks(_pose(x: 4, y: -2, hx: 3, hy: 5));
      expect(_at(blocks, 2, 0), 4);
      expect(_at(blocks, 2, 2), 3);
      // The first eye's white sits at x + hx - 30, y + hy - 4.
      expect(_at(blocks, 32, 0), 4 + 3 - 30);
      expect(_at(blocks, 32, 1), -2 + 5 - 4);
    });
  });

  group('pose interpolation', () {
    test('the offsets travel between two ticks and the flags land', () {
      final a = _pose(x: 0, y: 0, flags: 0, spin: 10);
      final b = _pose(x: 8, y: -4, flags: 3, spin: 5);
      final mid = lerpCharacterFrame(a, b, 0.5);
      expect(mid.x, 4);
      expect(mid.y, -2);
      expect(mid.spin, 8);
      expect(mid.flags, 3);
      expect(mid.visible, b.visible);
      final end = lerpCharacterFrame(a, b, 1);
      expect(end.x, 8);
      expect(end.spin, 5);
    });
  });

  group('skins', () {
    test('the classic skin keeps the original wool and ink', () {
      final blocks = bellamySheepBlocks(_pose());
      expect(_at(blocks, 1, 1), kBellamyClassicSkin.wool.toDouble());
      expect(_at(blocks, 3, 2), kBellamyClassicSkin.ink.toDouble());
    });

    test('another skin recolours the wool and the ink', () {
      const cocoa = BellamySkin(
        name: 'Cocoa',
        wool: 0xc99a76,
        ink: 0x4a3228,
        fleece: 0xfff6ec,
      );
      final blocks = bellamySheepBlocks(_pose(), skin: cocoa);
      expect(_at(blocks, 1, 1), cocoa.wool.toDouble());
      expect(_at(blocks, 3, 2), cocoa.ink.toDouble());
      expect(_at(blocks, 1, 1), isNot(kBellamyClassicSkin.wool.toDouble()));
    });

    test('an unknown name falls back to the classic skin', () {
      expect(bellamySkinNamed('Retired').name, kBellamyClassicSkin.name);
      expect(bellamySkinNamed(null).name, kBellamyClassicSkin.name);
      expect(bellamySkinNamed('Cocoa').wool, kBellamySkins[1].wool);
    });
  });
}