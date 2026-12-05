import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/agent/agent_bounds.dart';

void main() {
  group('agent window layout', () {
    test('the character alone fills the window', () {
      final layout = agentWindowLayout(characterSize: const Size(240, 220));
      expect(layout.size, const Size(240, 220));
      expect(layout.characterBox, const Rect.fromLTWH(0, 0, 240, 220));
      expect(layout.bubbleBox, isNull);
    });

    test('a wider bubble grows the window and centers both boxes', () {
      final layout = agentWindowLayout(
        characterSize: const Size(240, 220),
        bubbleSize: const Size(340, 132),
      );
      expect(layout.size, const Size(340, 220 + 132 + kAgentBubbleGap));
      // The character keeps the bottom, centered under the wider bubble.
      expect(layout.characterBox, const Rect.fromLTWH(50, 146, 240, 220));
      expect(layout.bubbleBox, const Rect.fromLTWH(0, 0, 340, 132));
    });

    test('a narrower bubble does not shrink the character window', () {
      final layout = agentWindowLayout(
        characterSize: const Size(240, 220),
        bubbleSize: const Size(200, 100),
      );
      expect(layout.size.width, 240);
      expect(layout.characterBox.left, 0);
      expect(layout.bubbleBox, const Rect.fromLTWH(20, 0, 200, 100));
    });
  });

  group('clamp rect to area', () {
    const area = Rect.fromLTWH(0, 0, 200, 200);

    test('a rect already inside stays put', () {
      const rect = Rect.fromLTWH(10, 10, 100, 100);
      expect(clampRectToArea(rect, area), rect);
    });

    test('a rect past the right and bottom edges shifts back inside', () {
      const rect = Rect.fromLTWH(150, 150, 100, 100);
      expect(clampRectToArea(rect, area), const Rect.fromLTWH(100, 100, 100, 100));
    });

    test('a rect past the left and top edges shifts back inside', () {
      const rect = Rect.fromLTWH(-10, -20, 100, 100);
      expect(clampRectToArea(rect, area), const Rect.fromLTWH(0, 0, 100, 100));
    });

    test('a rect larger than the area keeps the area origin', () {
      const rect = Rect.fromLTWH(50, 60, 300, 300);
      expect(clampRectToArea(rect, area), const Rect.fromLTWH(0, 0, 300, 300));
    });
  });

  group('origin for layout change', () {
    final oldLayout = agentWindowLayout(characterSize: const Size(240, 220));
    final newLayout = agentWindowLayout(
      characterSize: const Size(240, 220),
      bubbleSize: const Size(340, 132),
    );

    test('the character center stays on screen at scale 1', () {
      final origin = originForLayoutChange(
        oldOrigin: const Offset(100, 100),
        oldLayout: oldLayout,
        newLayout: newLayout,
        scaleFactor: 1,
      );
      // Old center (220, 210); new character center (170, 256).
      expect(origin, const Offset(50, -46));
    });

    test('the character center stays on screen at scale 2', () {
      final origin = originForLayoutChange(
        oldOrigin: const Offset(100, 100),
        oldLayout: oldLayout,
        newLayout: newLayout,
        scaleFactor: 2,
      );
      expect(origin, const Offset(0, -192));
    });
  });

  group('origin for character target', () {
    final layout = agentWindowLayout(
      characterSize: const Size(240, 220),
      bubbleSize: const Size(340, 132),
    );

    test('the window clamps so the bubble stays on screen', () {
      final origin = originForCharacterTarget(
        target: const Offset(220, 210),
        layout: layout,
        scaleFactor: 1,
        area: const Rect.fromLTWH(0, 0, 400, 400),
      );
      // Unclamped origin (50, -46); the top shifts down to 0.
      expect(origin, const Offset(50, 0));
    });
  });
}