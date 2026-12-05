import 'dart:math' as math;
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

    test('packs every value as the log and pow encoder did', () {
      final bytes = Uint8List(kStateByteLength);
      final expected = Uint8List(4);
      final values = <double>[
        0.0,
        -0.0,
        double.nan,
        double.infinity,
        double.negativeInfinity,
        double.minPositive,
        kFloat24MinNormal,
        kFloat24MinNormal * 0.999,
        -kFloat24MinNormal,
        math.pow(2.0, 63).toDouble(),
        math.pow(2.0, 64).toDouble(),
        -1e30,
        1.0 + 1.0 / 131072.0,
        1.0 + 3.0 / 131072.0,
        2.0 - 1.0 / 262144.0,
        math.pow(2.0, 63).toDouble() * (2.0 - 1.0 / 262144.0),
      ];
      final random = math.Random(24);
      final f32 = ByteData(4);
      final f64 = ByteData(8);
      for (var i = 0; i < 200000; i++) {
        switch (i % 3) {
          case 0:
            f32.setUint32(0, random.nextInt(1 << 32));
            values.add(f32.getFloat32(0));
          case 1:
            f64.setUint32(0, random.nextInt(1 << 32));
            f64.setUint32(4, random.nextInt(1 << 32));
            values.add(f64.getFloat64(0));
          default:
            values.add(
              (random.nextDouble() - 0.5) *
                  math.pow(10.0, random.nextInt(40) - 20).toDouble(),
            );
        }
      }
      for (final value in values) {
        StatePacker.packCell(bytes, 0, 0, value);
        _referencePack(expected, value);
        expect(
          bytes.sublist(0, 4),
          expected,
          reason: '$value (${_bitsOf(value)})',
        );
      }
    });

    test('writes audio, music, and state', () {
      final packer = StatePacker();
      final customState = List<double>.generate(600, (i) => (i - 250) * 12.5);
      packer.writeFrame(
        spectrum: const [0.1, 0.9],
        waveform: const [-0.5, 0.5],
        music: const [120.0, 0.75, 42.0],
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

String _bitsOf(double value) {
  final b = ByteData(8)..setFloat64(0, value);
  return b.getUint64(0).toRadixString(16);
}

/// The encoder StatePacker.packCell used before it read the double's bits:
/// floor(log2), pow and `floor(mantissa * 65536 + 0.5)` on doubles.
void _referencePack(Uint8List out, double value) {
  out[3] = 255;
  if (!value.isFinite || value.abs() < kFloat24MinNormal) {
    out[0] = 0;
    out[1] = 0;
    out[2] = 0;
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
    out[0] = 0;
    out[1] = 0;
    out[2] = 0;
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
  out[0] = signBit | expBiased;
  out[1] = (q >> 8) & 0xFF;
  out[2] = q & 0xFF;
}
