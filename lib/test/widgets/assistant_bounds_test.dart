import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/assistant/assistant_bellamy.dart';
import 'package:rune/widgets/assistant/assistant_bounds.dart';

void main() {
  group('assistant window layout', () {
    test('the character keeps the bottom of the fixed overlay', () {
      final layout = assistantWindowLayout(characterSize: const Size(240, 220));
      expect(layout.size, kAssistantOverlaySize);
      expect(layout.characterBox, const Rect.fromLTWH(50, 140, 240, 220));
      expect(layout.bubbleBox, isNull);
    });

    test('a bubble does not resize the overlay or move the character', () {
      final alone = assistantWindowLayout(characterSize: const Size(240, 220));
      final layout = assistantWindowLayout(
        characterSize: const Size(240, 220),
        bubbleSize: const Size(340, 132),
      );
      expect(layout.size, alone.size);
      expect(layout.characterBox, alone.characterBox);
      expect(layout.bubbleBox!.width, 340);
      expect(layout.bubbleBox!.left, 0);
    });

    test('the tail tip rests just above the head and aims at it', () {
      final layout = assistantWindowLayout(
        characterSize: const Size(240, 220),
        bubbleSize: const Size(340, 132),
      );
      final head = bellamyHeadInBox(layout.characterBox);
      expect(layout.tailTipX, head.dx);
      expect(
        layout.bubbleBox!.bottom,
        closeTo(head.dy - kAssistantBubbleTipGap - kAssistantTailLength, 0.001),
      );
    });

    test('a narrower bubble stays centered over the character', () {
      final layout = assistantWindowLayout(
        characterSize: const Size(240, 220),
        bubbleSize: const Size(200, 100),
      );
      expect(layout.size, kAssistantOverlaySize);
      expect(layout.bubbleBox!.left, 70);
      expect(layout.bubbleBox!.width, 200);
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

  group('origin for character target', () {
    final layout = assistantWindowLayout(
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
      // Unclamped origin (50, -40); the top shifts down to 0.
      expect(origin, const Offset(50, 0));
    });
  });

  group('origin for command place', () {
    final layout = assistantWindowLayout(
      characterSize: const Size(240, 220),
      bubbleSize: const Size(340, 132),
    );
    const area = Rect.fromLTWH(0, 0, 800, 600);

    test('the resting place keeps the window where it rested', () {
      final origin = originForCommandPlace(
        restCenter: const Offset(600, 400),
        place: Offset.zero,
        layout: layout,
        scaleFactor: 1,
        area: area,
      );
      expect(origin, const Offset(430, 150));
    });

    test('a travel right clamps so the bubble stays on screen', () {
      final origin = originForCommandPlace(
        restCenter: const Offset(600, 400),
        place: const Offset(100, -50),
        layout: layout,
        scaleFactor: 1,
        area: area,
      );
      // Unclamped origin (530, 100); the right edge shifts back to 800.
      expect(origin, const Offset(460, 100));
    });

    test('a travel far off the top left clamps to the area origin', () {
      final origin = originForCommandPlace(
        restCenter: const Offset(600, 400),
        place: const Offset(-1000, -1000),
        layout: layout,
        scaleFactor: 1,
        area: area,
      );
      expect(origin, Offset.zero);
    });

    test('the place maps through the display scale', () {
      final origin = originForCommandPlace(
        restCenter: const Offset(600, 400),
        place: const Offset(50, 0),
        layout: layout,
        scaleFactor: 2,
        area: const Rect.fromLTWH(0, 0, 1600, 1200),
      );
      // Target (1300, 800); unclamped origin (960, 300), right edge 1640.
      expect(origin, const Offset(920, 300));
    });

    test('the character alone follows the place without a bubble', () {
      final alone = assistantWindowLayout(characterSize: const Size(240, 220));
      final origin = originForCommandPlace(
        restCenter: const Offset(300, 300),
        place: const Offset(40, -20),
        layout: alone,
        scaleFactor: 1,
        area: area,
      );
      expect(origin, const Offset(170, 30));
    });
  });
}