import 'dart:math' as math;
import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/widgets/assistant/assistant_bellamy.dart';
import 'package:rune/widgets/assistant/assistant_renderer.dart';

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
      final both = bellamySheepBlocks(_pose(flags: 16 | 256));
      expect(_at(both, 3, 0), 0.0);
      expect(_at(both, 3, 1), 1.0);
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
      expect(bellamySkinNamed('Retired').name, kBellamyClassicSkin.name);
      expect(bellamySkinNamed(null).name, kBellamyClassicSkin.name);
      expect(bellamySkinNamed('Cocoa').name, kBellamyClassicSkin.name);
      expect(bellamySkinNamed('Punk').id, 6);
    });

    test('only the punk and the cowboy wear spurred boots', () {
      for (final skin in kBellamySkins) {
        final blocks = bellamySheepBlocks(_pose(), skin: skin);
        final boots = skin.id == 6 || skin.id == 7;
        expect(_at(blocks, 3, 3), boots ? 1.0 : 0.0, reason: skin.name);
        final boot = switch (skin.id) {
          6 => 0xff0080,
          7 => 0x804000,
          _ => 0x3b3047,
        };
        expect(_at(blocks, 3, 2), boot.toDouble(), reason: skin.name);
      }
    });

    test('the pink and the punk outfits recolour the wool', () {
      expect(
        _at(bellamySheepBlocks(_pose(), skin: kBellamySkins[3]), 1, 1),
        0xff70ed.toDouble(),
      );
      expect(
        _at(bellamySheepBlocks(_pose(), skin: kBellamySkins[6]), 1, 1),
        0xff80ff.toDouble(),
      );
      for (final id in [0, 1, 2, 4, 5, 7]) {
        expect(
          _at(bellamySheepBlocks(_pose(), skin: kBellamySkins[id]), 1, 1),
          0xfffaeb.toDouble(),
        );
      }
    });

    test('the pink outfit draws sunglasses instead of eyes', () {
      final blocks = bellamySheepBlocks(_pose(), skin: kBellamySkins[3]);
      // Two flat-topped lenses (ellipse below, kind 5) and their bar.
      expect(_at(blocks, 33, 2), 5.0); // start, later
      expect(_at(blocks, 33, 1), closeTo(-6.2, 1e-4)); // the cut at headY - 6.2
      expect(_at(blocks, 32, 2), closeTo(5.8, 1e-4)); // the lens radii
      expect(_at(blocks, 32, 3), closeTo(5.8, 1e-4));
      expect(_at(blocks, 35, 2), 5 + 8 + 32.0); // union, flat
      expect(_at(blocks, 35, 3), 0x858a94.toDouble());
      expect(_at(blocks, 37, 2), 34.0); // the bar, a flat segment
      expect(_at(blocks, 37, 3), 0x858a94.toDouble());
      expect(_at(blocks, 36, 0), -46.0);
      expect(_at(blocks, 36, 2), -22.0);
      // The three marks the second eye would use stay off.
      for (var i = 3; i < 6; i++) {
        expect(_at(blocks, 32 + 2 * i + 1, 2), 0.0);
      }
    });

    test('the pink outfit crests and hangs an earring', () {
      final blocks = bellamySheepBlocks(_pose(), skin: kBellamySkins[3]);
      // Three crest spikes rise from (headX + 1, headY - 12).
      for (var i = 6; i < 9; i++) {
        expect(_at(blocks, 32 + 2 * i + 1, 2), 34.0);
        expect(_at(blocks, 32 + 2 * i + 1, 3), 0xff70ed.toDouble());
        expect(_at(blocks, 32 + 2 * i, 0), -35 + 1);
        expect(_at(blocks, 32 + 2 * i, 1), -12);
      }
      expect(_at(blocks, 32 + 12, 2), -35 + 1 + 4);
      expect(_at(blocks, 32 + 12, 3), -12 - 10);
      // The earring: a white bar and a gold foot.
      expect(_at(blocks, 32 + 2 * 9 + 1, 2), 2.0); // segment, start, later
      expect(_at(blocks, 32 + 2 * 10 + 1, 2), 2 + 8 + 32.0);
      expect(_at(blocks, 32 + 2 * 10 + 1, 3), 0xffeb0d.toDouble());
      // With the ear down the earring hangs straight from its attach.
      expect(_at(blocks, 32 + 18, 0), closeTo(-35 - 18.8, 1e-4));
      expect(_at(blocks, 32 + 18, 1), closeTo(-7.5, 1e-4));
      expect(_at(blocks, 32 + 18, 3), closeTo(-7.5 + 5.8, 1e-4));
    });

    test('the crest turns yellow where an eye is wide', () {
      final blocks = bellamySheepBlocks(
        _pose(flags: 4 | 8),
        skin: kBellamySkins[3],
      );
      for (var i = 6; i < 9; i++) {
        expect(_at(blocks, 32 + 2 * i + 1, 3), 0xffff00.toDouble());
      }
      final right = bellamySheepBlocks(_pose(flags: 8), skin: kBellamySkins[3]);
      expect(_at(right, 32 + 2 * 6 + 1, 3), 0xffff00.toDouble());
      expect(_at(right, 32 + 2 * 7 + 1, 3), 0xff70ed.toDouble());
      expect(_at(right, 32 + 2 * 8 + 1, 3), 0xff70ed.toDouble());
    });

    test('crest override flags light each of the three spikes independently', () {
      const override = 1 << 13;
      const rightBit = 1 << 14;
      const leftBit = 1 << 15;
      const midBit = 1 << 16;

      final onlyRight = bellamySheepBlocks(
        _pose(flags: 8 | override | rightBit),
        skin: kBellamySkins[3],
      );
      expect(_at(onlyRight, 32 + 2 * 6 + 1, 3), 0xffff00.toDouble());
      expect(_at(onlyRight, 32 + 2 * 7 + 1, 3), 0xff70ed.toDouble());
      expect(_at(onlyRight, 32 + 2 * 8 + 1, 3), 0xff70ed.toDouble());

      final onlyLeft = bellamySheepBlocks(
        _pose(flags: 8 | override | leftBit),
        skin: kBellamySkins[3],
      );
      expect(_at(onlyLeft, 32 + 2 * 6 + 1, 3), 0xff70ed.toDouble());
      expect(_at(onlyLeft, 32 + 2 * 7 + 1, 3), 0xffff00.toDouble());
      expect(_at(onlyLeft, 32 + 2 * 8 + 1, 3), 0xff70ed.toDouble());

      final onlyMid = bellamySheepBlocks(
        _pose(flags: 8 | override | midBit),
        skin: kBellamySkins[3],
      );
      expect(_at(onlyMid, 32 + 2 * 6 + 1, 3), 0xff70ed.toDouble());
      expect(_at(onlyMid, 32 + 2 * 7 + 1, 3), 0xff70ed.toDouble());
      expect(_at(onlyMid, 32 + 2 * 8 + 1, 3), 0xffff00.toDouble());

      final noneLit = bellamySheepBlocks(
        _pose(flags: 8 | override),
        skin: kBellamySkins[3],
      );
      expect(_at(noneLit, 32 + 2 * 6 + 1, 3), 0xff70ed.toDouble());
      expect(_at(noneLit, 32 + 2 * 7 + 1, 3), 0xff70ed.toDouble());
      expect(_at(noneLit, 32 + 2 * 8 + 1, 3), 0xff70ed.toDouble());
    });

    test('the punk crest adds two spikes and keeps the earring', () {
      final blocks = bellamySheepBlocks(_pose(), skin: kBellamySkins[6]);
      for (var i = 6; i < 11; i++) {
        expect(_at(blocks, 32 + 2 * i + 1, 2), 34.0);
        expect(_at(blocks, 32 + 2 * i + 1, 3), 0xff0080.toDouble());
      }
      // The two extra spikes bend the first two outward.
      expect(_at(blocks, 32 + 2 * 9, 0), -35 + 1 + 4);
      expect(_at(blocks, 32 + 2 * 9, 2), -35 + 1 + 8);
      expect(_at(blocks, 32 + 2 * 10, 2), -35 + 1 - 6);
      expect(_at(blocks, 32 + 2 * 11 + 1, 2), 2.0);
      expect(_at(blocks, 32 + 2 * 12 + 1, 3), 0xffeb0d.toDouble());
      for (var i = 13; i < 16; i++) {
        expect(_at(blocks, 32 + 2 * i + 1, 2), 0.0);
      }
    });

    test('the earring swings back against the ear\'s turn', () {
      // The left ear turns up by 1.05; the earring swings by -0.35 of its own
      // and both turns carry its bars back into the canvas.
      final blocks = bellamySheepBlocks(
        _pose(ears: [0, 1.05]),
        skin: kBellamySkins[3],
      );
      (double, double) turn(
        (double, double) p,
        (double, double) pivot,
        double angle,
      ) {
        final c = math.cos(angle);
        final s = math.sin(angle);
        final dx = p.$1 - pivot.$1;
        final dy = p.$2 - pivot.$2;
        return (pivot.$1 + dx * c - dy * s, pivot.$2 + dx * s + dy * c);
      }

      const earPivot = (-38.5, -11.2);
      const attach = (-53.8, -7.5);
      (double, double) place((double, double) p) =>
          turn(turn(p, attach, -0.35), earPivot, 1.05);
      final top = place(attach);
      final bottom = place((attach.$1, attach.$2 + 5.8));
      expect(_at(blocks, 32 + 18, 0), closeTo(top.$1, 1e-3));
      expect(_at(blocks, 32 + 18, 1), closeTo(top.$2, 1e-3));
      expect(_at(blocks, 32 + 18, 2), closeTo(bottom.$1, 1e-3));
      expect(_at(blocks, 32 + 18, 3), closeTo(bottom.$2, 1e-3));
      // The swung earring differs from the still one.
      final still = bellamySheepBlocks(_pose(), skin: kBellamySkins[3]);
      expect(_at(blocks, 32 + 18, 0), isNot(closeTo(_at(still, 32 + 18, 0), 1)));
    });

    test('the bow flips on the flip flag every other two ticks', () {
      // Without the flip flag the wings lie horizontal at every tick.
      for (final tick in [0, 2]) {
        final blocks = bellamySheepBlocks(
          _pose(),
          tick: tick,
          skin: kBellamySkins[1],
        );
        expect(_at(blocks, 32 + 12, 2), -34 - 9.0);
        expect(_at(blocks, 32 + 12, 3), -16.0);
        expect(_at(blocks, 32 + 14, 2), -34 + 9.0);
      }
      // On the flip flag the bow turns vertical on tick & 2 == 0.
      final turned = bellamySheepBlocks(
        _pose(flags: 128),
        tick: 0,
        skin: kBellamySkins[1],
      );
      expect(_at(turned, 32 + 12, 2), -34.0);
      expect(_at(turned, 32 + 12, 3), -16 - 9.0);
      expect(_at(turned, 32 + 14, 3), -16 + 9.0);
      final flat = bellamySheepBlocks(
        _pose(flags: 128),
        tick: 2,
        skin: kBellamySkins[1],
      );
      expect(_at(flat, 32 + 12, 2), -34 - 9.0);
      expect(_at(flat, 32 + 12, 3), -16.0);
      // Two triangles (kind 6) and a grain-painted knot.
      expect(_at(turned, 33 + 12, 2), 6.0);
      expect(_at(turned, 33 + 14, 2), 6 + 8.0);
      expect(_at(turned, 33 + 16, 2), 1 + 8 + 64.0);
      expect(_at(turned, 33 + 16, 3), 0xff99a8.toDouble());
    });

    test('the top hat stacks three boxes', () {
      final blocks = bellamySheepBlocks(_pose(), skin: kBellamySkins[2]);
      // The crown, the brim and the red band, all boxes (kind 3).
      expect(_at(blocks, 33 + 12, 2), 3.0);
      expect(_at(blocks, 33 + 14, 2), 3 + 8 + 32.0);
      expect(_at(blocks, 33 + 14, 3), 0x3b3047.toDouble());
      expect(_at(blocks, 33 + 16, 2), 3 + 32.0);
      expect(_at(blocks, 33 + 16, 3), 0xe03d33.toDouble());
      expect(_at(blocks, 32 + 12, 1), -23.0);
      expect(_at(blocks, 32 + 12, 2), 8.5);
      expect(_at(blocks, 32 + 12, 3), 9.0);
      expect(_at(blocks, 32 + 14, 1), -13.5);
      expect(_at(blocks, 32 + 14, 2), 17.0);
      expect(_at(blocks, 32 + 16, 1), closeTo(-15.8, 1e-4));
      for (var i = 9; i < 16; i++) {
        expect(_at(blocks, 32 + 2 * i + 1, 2), 0.0);
      }
    });

    test('the red cap turns its visor with the flip flag', () {
      final left = bellamySheepBlocks(_pose(), skin: kBellamySkins[4]);
      // The dome is an ellipse above its cut (kind 4).
      expect(_at(left, 33 + 12, 2), 4.0);
      expect(_at(left, 33 + 12, 1), closeTo(-12.2, 1e-4));
      expect(_at(left, 32 + 12, 2), closeTo(11.2, 1e-4));
      expect(_at(left, 32 + 12, 3), 7.5);
      // The visor points left, and right on the flip flag.
      expect(_at(left, 33 + 14, 2), 2 + 8 + 64.0);
      expect(_at(left, 33 + 14, 3), 0xf02929.toDouble());
      expect(_at(left, 32 + 14, 2), -53.5);
      final right = bellamySheepBlocks(
        _pose(flags: 128),
        skin: kBellamySkins[4],
      );
      expect(_at(right, 32 + 14, 0), -30.0);
      expect(_at(right, 32 + 14, 2), -13.5);
    });

    test('the peace badge outfit draws round glasses and a badge', () {
      final blocks = bellamySheepBlocks(
        _pose(x: 4, y: -2),
        skin: kBellamySkins[5],
      );
      // Round glasses: two rims and their bar.
      expect(_at(blocks, 33, 2), 1.0); // circle, start, later
      expect(_at(blocks, 33, 0), closeTo(4.8, 1e-4));
      expect(_at(blocks, 35, 2), 1 + 8 + 32.0);
      expect(_at(blocks, 35, 3), 0xcccccc.toDouble());
      expect(_at(blocks, 37, 2), 34.0);
      // The badge sits on the body at (x + 20, y - 3).
      expect(_at(blocks, 32 + 12, 0), 24.0);
      expect(_at(blocks, 32 + 12, 1), -5.0);
      expect(_at(blocks, 33 + 12, 2), 33.0);
      expect(_at(blocks, 33 + 14, 2), 2.0);
      expect(_at(blocks, 33 + 16, 2), 2 + 8.0);
      expect(_at(blocks, 33 + 18, 2), 2 + 8 + 32.0);
      expect(_at(blocks, 33 + 18, 3), 0x3b3047.toDouble());
      expect(_at(blocks, 32 + 16, 2), closeTo(24 + 3.8, 1e-4));
      expect(_at(blocks, 32 + 18, 2), closeTo(24 - 3.8, 1e-4));
    });

    test('the cowboy hat dents its dome and tips its brim', () {
      final blocks = bellamySheepBlocks(_pose(), skin: kBellamySkins[7]);
      // Nine marks: dome, dent, two brim tips, the brim, the band's two bars,
      // the dome again within, and the dent cut flat.
      final codes = [
        4.0, // dome: ellipse above, start, later
        1 + 16.0, // dent: circle, cut, later
        2 + 8.0, // left tip: segment, union, later
        2 + 8.0, // right tip
        2 + 8 + 64.0, // brim: segment, union, grain
        2.0, // band: segment, start, later
        2 + 8.0, // band's fold: segment, union, later
        4 + 24.0, // dome: ellipse above, within, later
        1 + 16 + 32.0, // dent: circle, cut, flat
      ];
      for (var i = 0; i < codes.length; i++) {
        expect(_at(blocks, 33 + 12 + 2 * i, 2), codes[i]);
      }
      expect(_at(blocks, 33 + 12, 1), -12.5); // the dome's cut
      expect(_at(blocks, 33 + 20, 3), 0x8c470a.toDouble()); // the brim
      expect(_at(blocks, 33 + 28, 3), 0x522400.toDouble()); // the dent
      // The brim tips down without the flip flag and up with it.
      expect(_at(blocks, 32 + 16, 3), -13.5 - 3.0);
      final flipped = bellamySheepBlocks(
        _pose(flags: 128),
        skin: kBellamySkins[7],
      );
      expect(_at(flipped, 32 + 16, 3), -13.5 + 3.0);
      // The last mark slot stays off.
      expect(_at(blocks, 33 + 30, 2), 0.0);
    });

    test('every skin keeps its marks inside a sane box', () {
      for (final skin in kBellamySkins) {
        final blocks = bellamySheepBlocks(_pose(flags: 128), skin: skin);
        expect(_at(blocks, 31, 0), lessThan(_at(blocks, 31, 2)));
        expect(_at(blocks, 31, 1), lessThan(_at(blocks, 31, 3)));
        for (var i = 0; i < 16; i++) {
          if (_at(blocks, 33 + 2 * i, 2) > 0.5) {
            expect(_at(blocks, 32 + 2 * i, 0), greaterThan(_at(blocks, 31, 0)));
            expect(_at(blocks, 32 + 2 * i, 0), lessThan(_at(blocks, 31, 2)));
          }
        }
      }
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
      final blocks = bellamySheepBlocks(_pose());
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

    test('head circle keeps the right ear unclipped past the tail edge', () async {
      TestWidgetsFlutterBinding.ensureInitialized();
      // At the rightmost point of HeadCircle, hx = 70 puts headX at +35 and the
      // right ear around +50.8 (past the body's +46 right bound).
      final blocks = bellamySheepBlocks(_pose(hx: 70));
      const canvas = Rect.fromLTWH(0, 0, 220, 220);
      final runs = await bellamySheepInputRects(blocks, canvas);
      final scale = 220 / kBellamyCanvasWidth;
      final rightEarCenter = Offset(110 + 51 * scale, 110 - 3.5 * scale);
      expect(runs.any((r) => r.contains(rightEarCenter)), isTrue);
    });
  });
}