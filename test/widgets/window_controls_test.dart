import 'dart:ui' show PointerDeviceKind;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/title_bar/window_icon_button.dart';

void main() {
  group('WindowIconButton', () {
    testWidgets('uses exact Windows 10 close button hover and pressed colors', (
      tester,
    ) async {
      var pressedCount = 0;

      await tester.pumpWidget(
        FluentApp(
          home: Align(
            alignment: Alignment.topRight,
            child: WindowIconButton(
              hoverColor: const Color(0xFFE81123),
              pressedColor: const Color(0xFFF1707A),
              hoverIconColor: Colors.white,
              pressedIconColor: Colors.white,
              onPressed: () => pressedCount++,
              child: const Center(
                child: Icon(FluentIcons.chrome_close, size: 12),
              ),
            ),
          ),
        ),
      );

      final containerFinder = find.descendant(
        of: find.byType(WindowIconButton),
        matching: find.byType(Container),
      );
      final iconFinder = find.byIcon(FluentIcons.chrome_close);

      BoxDecoration decoration() =>
          tester.widget<Container>(containerFinder).decoration! as BoxDecoration;

      // Default state is transparent.
      expect(decoration().color, Colors.transparent);

      // Hover state matches Windows 10 #E81123 with white icon.
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: Offset.zero);
      await tester.pump();
      await mouse.moveTo(tester.getCenter(containerFinder));
      await tester.pump();

      expect(decoration().color, const Color(0xFFE81123));
      final hoverIconTheme = IconTheme.of(tester.element(iconFinder));
      expect(hoverIconTheme.color, Colors.white);

      // Pressed state matches Windows 10 #F1707A with white icon.
      await mouse.down(tester.getCenter(containerFinder));
      await tester.pump();

      expect(decoration().color, const Color(0xFFF1707A));
      final pressedIconTheme = IconTheme.of(tester.element(iconFinder));
      expect(pressedIconTheme.color, Colors.white);

      // Releasing inside triggers onPressed and restores hover color.
      await mouse.up();
      await tester.pump();

      expect(pressedCount, 1);
      expect(decoration().color, const Color(0xFFE81123));

      // Moving out restores transparent background.
      await mouse.moveTo(Offset.zero);
      await tester.pump();

      expect(decoration().color, Colors.transparent);
    });

    testWidgets('preserves theme-based colors for non-close buttons', (
      tester,
    ) async {
      final theme = FluentThemeData.light();

      await tester.pumpWidget(
        FluentApp(
          theme: theme,
          home: Align(
            alignment: Alignment.topRight,
            child: WindowIconButton(
              onPressed: () {},
              child: const Center(
                child: Icon(FluentIcons.chrome_minimize, size: 12),
              ),
            ),
          ),
        ),
      );

      final containerFinder = find.descendant(
        of: find.byType(WindowIconButton),
        matching: find.byType(Container),
      );
      BoxDecoration decoration() =>
          tester.widget<Container>(containerFinder).decoration! as BoxDecoration;

      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: Offset.zero);
      await tester.pump();
      await mouse.moveTo(tester.getCenter(containerFinder));
      await tester.pump();

      expect(
        decoration().color,
        theme.resources.textFillColorPrimary.withValues(alpha: 0.08),
      );

      await mouse.down(tester.getCenter(containerFinder));
      await tester.pump();

      expect(
        decoration().color,
        theme.resources.textFillColorPrimary.withValues(alpha: 0.12),
      );
    });
  });
}
