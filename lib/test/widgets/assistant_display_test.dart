import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/assistant/assistant_display.dart';

void main() {
  group('fromFlat', () {
    test('scales a monitor’s logical rects into native pixels', () {
      final displays = AssistantDisplay.fromFlat([
        10, 20, 100, 200, // geometry
        10, 30, 100, 180, // work area
        2, 1, // scale, primary
      ]);

      expect(displays, hasLength(1));
      final display = displays.single;
      expect(display.scale, 2);
      expect(display.primary, isTrue);
      expect(display.nativeBounds, const Rect.fromLTWH(20, 40, 200, 400));
      expect(display.nativeWorkArea, const Rect.fromLTWH(20, 60, 200, 360));
    });

    test('reads each monitor and keeps the primary flag', () {
      final displays = AssistantDisplay.fromFlat([
        0, 0, 800, 600, 0, 0, 800, 600, 1, 0, //
        800, 0, 1920, 1080, 800, 0, 1920, 1040, 1, 1,
      ]);

      expect(displays, hasLength(2));
      expect(displays[0].primary, isFalse);
      expect(displays[1].primary, isTrue);
      expect(displays[1].nativeBounds, const Rect.fromLTWH(800, 0, 1920, 1080));
      expect(
        displays[1].nativeWorkArea,
        const Rect.fromLTWH(800, 0, 1920, 1040),
      );
    });

    test('ignores a trailing partial monitor and an empty list', () {
      expect(AssistantDisplay.fromFlat(const []), isEmpty);
      expect(AssistantDisplay.fromFlat([0, 0, 100, 100, 0]), isEmpty);
    });
  });
}