import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/visualizer/engine/scene_uniforms.dart';

const _shaderDir = 'lib/shaders/visualizer';

final _helpers = File('$_shaderDir/state_helpers.glsl').readAsStringSync();
final _uniforms = File('$_shaderDir/state_uniforms.glsl').readAsStringSync();

int _arrayFloats(String name) {
  final match = RegExp('uniform vec4 $name\\[(\\d+)\\];').firstMatch(_uniforms);
  expect(match, isNotNull, reason: 'state_uniforms.glsl declares $name');
  return int.parse(match!.group(1)!) * 4;
}

/// Offset of a frame field from its `#define rvReadX(idx) RV_FRAME(N + ...)`.
int _frameOffset(String reader) {
  final match = RegExp(
    '#define $reader\\(idx\\) RV_FRAME\\((?:(\\d+) \\+ )?int\\(idx\\)\\)',
  ).firstMatch(_uniforms);
  expect(match, isNotNull, reason: 'state_uniforms.glsl defines $reader');
  return int.parse(match!.group(1) ?? '0');
}

int _floatsOf(String type) => switch (type) {
  'float' => 1,
  'vec2' => 2,
  'vec3' => 3,
  'vec4' => 4,
  _ => throw ArgumentError(type),
};

final _floatUniform = RegExp(
  r'^uniform (float|vec2|vec3|vec4) \w+;',
  multiLine: true,
);

void main() {
  test('uniform arrays in state_uniforms.glsl match SceneUniforms', () {
    expect(_helpers, contains('#include "state_uniforms.glsl"'));
    expect(_arrayFloats('uFrame'), kSceneFrameFloats);
    expect(_arrayFloats('uHead'), kSceneHeadFloats);
  });

  test('each frame field lands where its GLSL reader looks', () {
    final uniforms = SceneUniforms()
      ..write(
        params: const [11, 12],
        inputs: const [21],
        shot: const [31],
        look: const [41],
        post: const [51],
        core: const [61],
        state: const [71, 72, 73],
      );
    final v = uniforms.values;
    expect(v[_frameOffset('rvReadParam')], 11);
    expect(v[_frameOffset('rvReadParam') + 1], 12);
    expect(v[_frameOffset('rvReadInput')], 21);
    expect(v[_frameOffset('rvReadShot')], 31);
    expect(v[_frameOffset('rvReadLook')], 41);
    expect(v[_frameOffset('rvReadPost')], 51);
    expect(v[_frameOffset('rvReadCore')], 61);
    expect(v[kSceneFrameFloats], 71);
    expect(v[kSceneFrameFloats + 2], 73);
  });

  test('short lists are zero-padded, long lists cut, non-finite values zeroed', () {
    final uniforms = SceneUniforms();
    uniforms.write(
      params: List<double>.filled(200, 5),
      inputs: const [double.nan, double.infinity, 3],
      shot: const [],
      look: const [],
      post: const [],
      core: const [],
      state: List<double>.filled(kSceneHeadFloats + 10, 9),
    );
    final v = uniforms.values;
    final inputsAt = _frameOffset('rvReadInput');
    expect(v[inputsAt - 1], 5, reason: 'last param');
    expect(v[inputsAt], 0);
    expect(v[inputsAt + 1], 0);
    expect(v[inputsAt + 2], 3);
    expect(v[inputsAt + 3], 0);
    expect(v.last, 9);

    uniforms.write(
      params: const [],
      inputs: const [],
      shot: const [],
      look: const [],
      post: const [],
      core: const [],
      state: const [1],
    );
    expect(v[0], 0, reason: 'a shorter frame clears the previous values');
    expect(v[kSceneFrameFloats + 1], 0);
  });

  test('every scene shader puts exactly the standard uniforms before the block', () {
    // Files that include state_helpers.glsl directly; shaders that include one
    // of them inherit its uniforms first.
    final sources = Directory(_shaderDir)
        .listSync()
        .whereType<File>()
        .where((f) => f.path.endsWith('.frag') || f.path.endsWith('.glsl'))
        .toList();
    var checked = 0;
    for (final file in sources) {
      final text = file.readAsStringSync();
      final include = text.indexOf('#include "state_helpers.glsl"');
      if (include < 0) continue;
      checked++;
      final before = _floatUniform
          .allMatches(text.substring(0, include))
          .fold(0, (sum, m) => sum + _floatsOf(m.group(1)!));
      expect(
        before,
        kSceneFrameUniformOffset,
        reason: '${file.path} declares the 22 standard floats before the block',
      );
      expect(
        _floatUniform.hasMatch(text.substring(include)),
        isFalse,
        reason: '${file.path} declares no float uniform after the block',
      );
    }
    expect(checked, greaterThanOrEqualTo(10));
  });
}
