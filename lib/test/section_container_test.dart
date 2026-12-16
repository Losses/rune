import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import '../widgets/section/section_container.dart';

Widget _wrap(Widget child) {
  return FluentApp(
    home: ScaffoldPage(
      content: Align(alignment: Alignment.topLeft, child: child),
    ),
  );
}

void main() {
  group('HorizontalSectionContainer', () {
    testWidgets('renders title and child and triggers onTitleTap on pointer up', (
      tester,
    ) async {
      var tapped = 0;

      await tester.pumpWidget(
        _wrap(
          HorizontalSectionContainer(
            title: 'Listening',
            onTitleTap: () => tapped++,
            child: const SizedBox(
              width: 240,
              height: 80,
              child: Text('Body content'),
            ),
          ),
        ),
      );

      expect(find.text('Listening'), findsOneWidget);
      expect(find.text('Body content'), findsOneWidget);

      final titleTopLeft = tester.getTopLeft(find.text('Listening'));
      await tester.tapAt(titleTopLeft + const Offset(8, 8));
      await tester.pump();

      expect(tapped, 1);
    });

    testWidgets('widthFor returns positive width >= childWidth + padding', (
      tester,
    ) async {
      late double measuredWidth;
      const childWidth = 300.0;
      const padding = HorizontalSectionContainer.defaultPadding;

      await tester.pumpWidget(
        _wrap(
          Builder(
            builder: (context) {
              measuredWidth = HorizontalSectionContainer.widthFor(
                context,
                'Top charts',
                childWidth,
              );
              return const SizedBox.shrink();
            },
          ),
        ),
      );

      expect(measuredWidth, greaterThan(0));
      expect(measuredWidth, greaterThanOrEqualTo(childWidth + padding.horizontal));
    });
  });

  group('VerticalSectionContainer', () {
    testWidgets('renders non-CJK uppercase rotated title and triggers onTitleTap', (
      tester,
    ) async {
      var tapped = 0;

      await tester.pumpWidget(
        _wrap(
          VerticalSectionContainer(
            title: 'Activity',
            onTitleTap: () => tapped++,
            child: const SizedBox(
              width: 260,
              height: 160,
              child: Text('Activity body'),
            ),
          ),
        ),
      );

      expect(find.byType(RotatedBox), findsOneWidget);
      expect(find.text('ACTIVITY'), findsOneWidget);
      expect(find.text('Activity body'), findsOneWidget);

      await tester.tap(find.byType(RotatedBox));
      await tester.pump();

      expect(tapped, 1);
    });

    testWidgets('renders CJK title via vertical Wrap without RotatedBox', (
      tester,
    ) async {
      const cjkTitle = '\u6b4c\u66f2';

      await tester.pumpWidget(
        _wrap(
          const VerticalSectionContainer(
            title: cjkTitle,
            child: SizedBox(
              width: 240,
              height: 140,
              child: Text('CJK section body'),
            ),
          ),
        ),
      );

      expect(find.byType(RotatedBox), findsNothing);
      expect(find.byType(Wrap), findsOneWidget);
      expect(find.text('\u6b4c'), findsOneWidget);
      expect(find.text('\u66f2'), findsOneWidget);
      expect(find.text('CJK section body'), findsOneWidget);
    });

    testWidgets(
      'builds cleanly inside IntrinsicHeight and IntrinsicWidth without throwing',
      (tester) async {
        await tester.pumpWidget(
          _wrap(
            const IntrinsicWidth(
              child: IntrinsicHeight(
                child: VerticalSectionContainer(
                  title: 'Activity',
                  child: SizedBox(
                    width: 240,
                    height: 120,
                    child: Text('Intrinsic body'),
                  ),
                ),
              ),
            ),
          ),
        );

        expect(tester.takeException(), isNull);
        expect(find.text('ACTIVITY'), findsOneWidget);
        expect(find.text('Intrinsic body'), findsOneWidget);
      },
    );
  });

  group('SectionContainer', () {
    testWidgets('switches between horizontal and vertical orientations', (
      tester,
    ) async {
      await tester.pumpWidget(
        _wrap(
          const SectionContainer(
            title: 'Habits',
            orientation: SectionTitleOrientation.horizontal,
            child: SizedBox(width: 200, height: 80, child: Text('Pane')),
          ),
        ),
      );

      expect(find.byType(HorizontalSectionContainer), findsOneWidget);
      expect(find.byType(VerticalSectionContainer), findsNothing);

      await tester.pumpWidget(
        _wrap(
          const SectionContainer(
            title: 'Habits',
            orientation: SectionTitleOrientation.vertical,
            child: SizedBox(width: 200, height: 80, child: Text('Pane')),
          ),
        ),
      );

      expect(find.byType(VerticalSectionContainer), findsOneWidget);
      expect(find.byType(HorizontalSectionContainer), findsNothing);
    });
  });
}
