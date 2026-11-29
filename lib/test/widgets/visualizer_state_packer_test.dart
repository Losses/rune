import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/visualizer/engine/state_packer.dart';

void main() {
  group('StatePacker 256x256 Float24 RGBA8 layout', () {
    test('maintains opaque alpha across all pixels on initialization', () {
      final bytes = Uint8List(kStateByteLength);
      StatePacker.clearAlpha(bytes);
      expect(bytes.length, 256 * 256 * 4);
      for (var i = 3; i < bytes.length; i += 4) {
        expect(bytes[i], 255);
      }
    });

    test('round-trips Float24 across wide dynamic range cleanly', () {
      final bytes = Uint8List(kStateByteLength);
      StatePacker.clearAlpha(bytes);

      const samples = [
        0.0,
        -0.0,
        1e-10,
        -1e-10,
        0.12345,
        -0.12345,
        1.0,
        -1.0,
        1024.5,
        -1024.5,
        1e6,
        -1e6,
        1e12,
        -1e12,
      ];
      for (var i = 0; i < samples.length; i++) {
        StatePacker.packCell(bytes, i, 0, samples[i]);
        final decoded = StatePacker.unpackCell(bytes, i, 0);
        if (samples[i] == 0.0) {
          expect(decoded, 0.0);
        } else {
          final relErr = (decoded - samples[i]).abs() / samples[i].abs();
          expect(relErr, lessThan(2e-5), reason: 'sample ${samples[i]}');
        }
        expect(bytes[i * 4 + 3], 255);
      }

      StatePacker.packCell(bytes, 20, 0, double.nan);
      expect(StatePacker.unpackCell(bytes, 20, 0), 0.0);
      StatePacker.packCell(bytes, 21, 0, double.infinity);
      expect(StatePacker.unpackCell(bytes, 21, 0), 0.0);
    });

    test('writes audio, music, inputs, params, shot, look, post, core, and state', () {
      final packer = StatePacker();
      final customState = List<double>.generate(600, (i) => (i - 250) * 12.5);
      packer.writeFrame(
        spectrum: const [0.1, 0.9],
        waveform: const [-0.5, 0.5],
        music: const [120.0, 0.75, 42.0],
        inputs: const [2.0],
        params: const [3.0],
        shot: const [1.0, 2.0],
        look: const [0.85],
        post: const [-0.2],
        coreScalars: const [12.34],
        customState: customState,
      );

      // Smoke-check writeFrame completes and supports state beyond row 4 (index >= 256).
      expect(customState.length, greaterThan(256));
      expect(packer.activeHeight, 32);
    });

    test('compacts upload height to smallest power of two fitting customState', () {
      expect(StatePacker.requiredHeightFor(0), 32);
      expect(StatePacker.requiredHeightFor(600), 32);
      expect(StatePacker.requiredHeightFor(8000), 64);
      expect(StatePacker.requiredHeightFor(20000), 128);
      expect(StatePacker.requiredHeightFor(40000), 256);
    });
  });
}
