import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/visualizer/engine/scene_spec.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // noise_tex.glsl reads the tile at (fract(p / 16) * 256 + 0.5) / 257 with
  // clamped bilinear filtering, so it wraps only if the texture is 257 texels
  // square and its last column and row repeat its first.
  test('the noise texture is a 257 texel tile whose last row and column wrap',
      () async {
    final bytes = File(kNoiseTextureAsset).readAsBytesSync();
    final codec = await ui.instantiateImageCodec(bytes);
    final image = (await codec.getNextFrame()).image;
    expect(image.width, 257);
    expect(image.height, 257);
    final rgba = (await image.toByteData())!;
    int grey(int x, int y) => rgba.getUint8((y * 257 + x) * 4);
    for (var i = 0; i < 257; i++) {
      expect(grey(256, i), grey(0, i), reason: 'column wrap at row $i');
      expect(grey(i, 256), grey(i, 0), reason: 'row wrap at column $i');
    }
    final values = {for (var i = 0; i < 257 * 257; i++) rgba.getUint8(i * 4)};
    expect(values.length, greaterThan(64), reason: 'the tile holds noise');

    // The noise runs on across the wrap: the step from the tile's last texel
    // (255) to the copy of its first (256) is no bigger than steps inside.
    var inside = 0;
    for (var y = 0; y < 257; y++) {
      for (var x = 0; x < 255; x++) {
        final dx = (grey(x + 1, y) - grey(x, y)).abs();
        final dy = (grey(y, x + 1) - grey(y, x)).abs();
        inside = [inside, dx, dy].reduce((a, b) => a > b ? a : b);
      }
    }
    for (var i = 0; i < 257; i++) {
      expect((grey(256, i) - grey(255, i)).abs(), lessThanOrEqualTo(inside),
          reason: 'seam across columns at row $i');
      expect((grey(i, 256) - grey(i, 255)).abs(), lessThanOrEqualTo(inside),
          reason: 'seam across rows at column $i');
    }
  });

  test('the noise texture is bundled and the scenes reading it bind it', () {
    final pubspec = File('pubspec.yaml').readAsStringSync();
    expect(pubspec, contains('    - $kNoiseTextureAsset\n'));
    for (final (spec, passId) in [
      (SceneRegistry.emojiTunnel, 'out'),
    ]) {
      final pass = spec.passes.singleWhere((p) => p.id == passId);
      expect(pass.inputs.whereType<PassInputNoise>(), hasLength(1),
          reason: spec.id);
    }
  });

  // The renderer binds pass inputs to samplers by position, so every shader a
  // pass runs on some tier declares one sampler per input, in input order.
  test('every pass binds one input per sampler, the noise at uNoise', () {
    for (final spec in SceneRegistry.all) {
      for (final pass in spec.passes) {
        final assets = {
          pass.shaderAsset,
          if (pass.liteShaderAsset != null) pass.liteShaderAsset!,
          if (pass.t0ShaderAsset != null) pass.t0ShaderAsset!,
        };
        for (final asset in assets) {
          final samplers = _samplersOf(File(asset));
          expect(samplers, hasLength(pass.inputs.length), reason: asset);
          for (var i = 0; i < pass.inputs.length; i++) {
            expect(
              samplers[i] == 'uNoise',
              pass.inputs[i] is PassInputNoise,
              reason: '$asset sampler $i is ${samplers[i]}',
            );
          }
        }
      }
    }
  });
}

/// `uniform sampler2D` names in declaration order, following quoted
/// `#include`s and the `#define`/`#ifdef`/`#ifndef` conditionals impellerc's
/// preprocessor applies (`NS_PASS_ARCH` drops `uArch`, `RV_NO_STATE` drops
/// the state readers).
List<String> _samplersOf(File shader, [Set<String>? seen, Set<String>? defines]) {
  final included = seen ?? <String>{};
  final macros = defines ?? <String>{};
  if (!included.add(shader.path)) return const [];
  final names = <String>[];
  // One entry per open conditional: whether its current branch is live, and
  // whether any of its branches has been taken (for `#else`).
  final conds = <List<bool>>[];
  bool live() => conds.every((c) => c[0]);
  for (final line in shader.readAsLinesSync()) {
    final define = RegExp(r'^#define (\w+)').firstMatch(line);
    if (define != null) {
      if (live()) macros.add(define.group(1)!);
      continue;
    }
    final cond = RegExp(r'^#(ifdef|ifndef) (\w+)').firstMatch(line);
    if (cond != null) {
      final defined = macros.contains(cond.group(2)!);
      final taken = cond.group(1) == 'ifdef' ? defined : !defined;
      conds.add([live() && taken, taken]);
      continue;
    }
    final elif = RegExp(r'^#elif\s+(!)?defined\((\w+)\)').firstMatch(line);
    if (elif != null && conds.isNotEmpty) {
      final c = conds.last;
      final parentLive = conds.length < 2 || conds[conds.length - 2][0];
      final defined = macros.contains(elif.group(2)!);
      final matched = elif.group(1) == '!' ? !defined : defined;
      final taken = !c[1] && matched;
      c[0] = parentLive && taken;
      c[1] = c[1] || taken;
      continue;
    }
    if (line.startsWith('#else') && conds.isNotEmpty) {
      final c = conds.last;
      final parentLive = conds.length < 2 || conds[conds.length - 2][0];
      c[0] = parentLive && !c[1];
      c[1] = true;
      continue;
    }
    if (line.startsWith('#endif') && conds.isNotEmpty) {
      conds.removeLast();
      continue;
    }
    if (!live()) continue;
    final include = RegExp(r'^#include "([^"]+)"').firstMatch(line);
    if (include != null) {
      final path = '${shader.parent.path}/${include.group(1)}';
      names.addAll(_samplersOf(File(path), included, macros));
      continue;
    }
    final sampler = RegExp(r'^uniform sampler2D (\w+);').firstMatch(line);
    if (sampler != null) names.add(sampler.group(1)!);
  }
  return names;
}
