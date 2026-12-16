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
      ], space: AssistantDesktopSpace.physical);

      expect(displays, hasLength(1));
      final display = displays.single;
      expect(display.unitScale, 2);
      expect(display.primary, isTrue);
      expect(display.bounds, const Rect.fromLTWH(20, 40, 200, 400));
      expect(display.workArea, const Rect.fromLTWH(20, 60, 200, 360));
    });

    test('D1 the logical space keeps rects as reported', () {
      final display = AssistantDisplay.fromFlat([
        10, 20, 100, 200, 10, 30, 100, 180, 2, 1, //
      ], space: AssistantDesktopSpace.logical).single;
      expect(display.bounds, const Rect.fromLTWH(10, 20, 100, 200));
      expect(display.workArea, const Rect.fromLTWH(10, 30, 100, 180));
      expect(display.unitScale, 1);
      expect(display.backingScale, 2);
    });

    test('D3 mixed DPI monitors do not overlap in the logical space', () {
      final displays = AssistantDisplay.fromFlat([
        0, 0, 1512, 982, 0, 33, 1512, 949, 2, 1, //
        1512, 0, 1920, 1080, 1512, 25, 1920, 1055, 1, 0,
      ], space: AssistantDesktopSpace.logical);
      expect(displays[0].bounds.overlaps(displays[1].bounds), isFalse);
    });

    test('reads each monitor and keeps the primary flag', () {
      final displays = AssistantDisplay.fromFlat([
        0, 0, 800, 600, 0, 0, 800, 600, 1, 0, //
        800, 0, 1920, 1080, 800, 0, 1920, 1040, 1, 1,
      ], space: AssistantDesktopSpace.physical);

      expect(displays, hasLength(2));
      expect(displays[0].primary, isFalse);
      expect(displays[1].primary, isTrue);
      expect(displays[1].bounds, const Rect.fromLTWH(800, 0, 1920, 1080));
      expect(
        displays[1].workArea,
        const Rect.fromLTWH(800, 0, 1920, 1040),
      );
    });

    test('ignores a trailing partial monitor and an empty list', () {
      expect(AssistantDisplay.fromFlat(const [], space: AssistantDesktopSpace.physical), isEmpty);
      expect(AssistantDisplay.fromFlat([0, 0, 100, 100, 0], space: AssistantDesktopSpace.physical), isEmpty);
    });
  });
}