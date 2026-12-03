import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';

/// The value of `pub const <name>: u32 = N;` in the runtime's transition code.
int _rustKind(String name) {
  final source = File('visualizer/src/transition.rs').readAsStringSync();
  final match = RegExp('pub const $name: u32 = (\\d+);').firstMatch(source);
  if (match == null) throw StateError('transition.rs does not define $name');
  return int.parse(match.group(1)!);
}

void main() {
  final fade = _rustKind('KIND_FADE');
  final dissolve = _rustKind('KIND_DISSOLVE');
  final flash = _rustKind('KIND_FLASH');

  group('compositePassNeeded', () {
    test('an SDR scene with no transition is shown as it is', () {
      expect(
        compositePassNeeded(
          sceneAlreadySdr: true,
          transitionKind: -1,
          transitionProgress: 0.0,
        ),
        isFalse,
      );
    });

    test('a kept frame (a fade at 0) of an SDR scene is shown as it is', () {
      expect(
        compositePassNeeded(
          sceneAlreadySdr: true,
          transitionKind: fade,
          transitionProgress: 0.0,
        ),
        isFalse,
      );
    });

    test('a fade under way goes through the pass', () {
      expect(
        compositePassNeeded(
          sceneAlreadySdr: true,
          transitionKind: fade,
          transitionProgress: 0.3,
        ),
        isTrue,
      );
    });

    test('other transitions go through the pass from their first frame', () {
      // A dissolve at 0 shows the held picture, not the scene.
      for (final kind in [dissolve, flash]) {
        expect(
          compositePassNeeded(
            sceneAlreadySdr: true,
            transitionKind: kind,
            transitionProgress: 0.0,
          ),
          isTrue,
          reason: 'kind $kind',
        );
      }
    });

    test('an HDR scene always goes through the pass', () {
      for (final kind in [-1, fade]) {
        expect(
          compositePassNeeded(
            sceneAlreadySdr: false,
            transitionKind: kind,
            transitionProgress: 0.0,
          ),
          isTrue,
          reason: 'kind $kind',
        );
      }
    });
  });
}
