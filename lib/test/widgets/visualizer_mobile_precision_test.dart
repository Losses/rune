import 'dart:io';
import 'dart:math' as math;

import 'package:flutter_test/flutter_test.dart';

// The visualizer shaders never declared a float precision, so Impeller's GLES
// backend compiled them at SPIRV-Cross's default mediump: fp16 on phone GPUs,
// fp32 on desktop. The raymarchers and the HDR-in-RGBA8 decode need fp32; at
// fp16 they tear silhouettes and fringe edges (the reported phone artifact).
// These tests pin the precision the mobile target will actually run at.

const _prelude = 'lib/shaders/visualizer/prelude.glsl';

/// Whether the shared prelude opts the mobile GLES target into fp32.
bool _declaresHighp() {
  final src = File(_prelude).readAsStringSync();
  return RegExp(r'^\s*precision\s+highp\s+float\s*;', multiLine: true)
      .hasMatch(src);
}

/// Round to the nearest binary16, the precision mediump maps to on phone GPUs.
double _half(double v) {
  if (v == 0 || v.isNaN || v.isInfinite) return v;
  final sign = v < 0 ? -1.0 : 1.0;
  final a = v.abs();
  if (a >= 65520.0) return sign * double.infinity;
  const subnormalStep = 5.960464477539063e-8; // 2^-24
  if (a < 6.103515625e-5) {
    return sign * (a / subnormalStep).roundToDouble() * subnormalStep;
  }
  final e = (math.log(a) / math.ln2).floor();
  final step = math.pow(2.0, e - 10).toDouble();
  return sign * (a / step).roundToDouble() * step;
}

/// rvDecodeHdr from prelude.glsl, evaluated at binary16 when [fp16].
double _decodeHdr(double stored, {required bool fp16}) {
  double r(double x) => fp16 ? _half(x) : x;
  final y = r(stored.clamp(0.0, 0.996));
  final y2 = r(y * y);
  final den = r(math.max(1.0 - y2, 1e-4));
  return r(y2 / den);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('the visualizer prelude declares highp float for the mobile target', () {
    expect(
      _declaresHighp(),
      isTrue,
      reason:
          'without precision highp float the GLES backend runs the visualizer '
          'at mediump (fp16) on phones, tearing the raymarched silhouettes',
    );
  });

  test('every visualizer fragment shader reaches the prelude precision', () {
    final dir = Directory('lib/shaders/visualizer');
    final frags = dir
        .listSync()
        .whereType<File>()
        .where((f) => f.path.endsWith('.frag'))
        .toList();
    expect(frags, isNotEmpty);
    for (final frag in frags) {
      final seen = <String>{};
      bool reachesPrelude(File file) {
        if (!seen.add(file.path)) return false;
        final src = file.readAsStringSync();
        if (file.path == _prelude) return true;
        for (final m in RegExp(r'#include\s+"([^"]+)"').allMatches(src)) {
          final inc = m.group(1)!;
          if (inc == 'prelude.glsl') return true;
          final next = File('lib/shaders/visualizer/$inc');
          if (next.existsSync() && reachesPrelude(next)) return true;
        }
        return false;
      }

      expect(
        reachesPrelude(frag),
        isTrue,
        reason: '${frag.path} must include the prelude that sets precision',
      );
    }
  });

  test('HDR decode at the mobile precision stays within 1% of fp32', () {
    final fp16 = !_declaresHighp();
    var worst = 0.0;
    var worstAt = 0.0;
    // Every texel the RGBA8 HDR buffer can hold, plus the decode clamp.
    final samples = <double>[
      for (var k = 0; k <= 254; k++) k / 255.0,
      0.996,
    ];
    for (final y in samples) {
      final reference = _decodeHdr(y, fp16: false);
      if (reference <= 1e-3) continue;
      final actual = _decodeHdr(y, fp16: fp16);
      final err = (actual - reference).abs() / reference;
      if (err > worst) {
        worst = err;
        worstAt = y;
      }
    }
    expect(
      worst,
      lessThanOrEqualTo(0.01),
      reason:
          'HDR decode at the declared mobile precision diverges by '
          '${(worst * 100).toStringAsFixed(2)}% at stored=$worstAt; fp16 '
          'rounding of y*y and 1-y*y fringes bright edges',
    );
  });
}