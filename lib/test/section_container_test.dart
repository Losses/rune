import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import '../widgets/section/section_container.dart';

Widget _wrap(Widget child, {TextDirection textDirection = TextDirection.ltr}) {
  return FluentApp(
    home: Directionality(
      textDirection: textDirection,
      child: ScaffoldPage(
        content: Align(alignment: Alignment.topLeft, child: child),
      ),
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

    testWidgets('forwards clipBehavior to VerticalSectionContainer', (
      tester,
    ) async {
      await tester.pumpWidget(
        _wrap(
          const SectionContainer(
            title: 'Habits',
            orientation: SectionTitleOrientation.vertical,
            clipBehavior: Clip.hardEdge,
            child: SizedBox(width: 200, height: 80, child: Text('Clipped pane')),
          ),
        ),
      );

      final vertical = tester.widget<VerticalSectionContainer>(
        find.byType(VerticalSectionContainer),
      );
      expect(vertical.clipBehavior, Clip.hardEdge);
      expect(tester.takeException(), isNull);
    });
  });

  group('Semantics and RTL layout', () {
    testWidgets(
      'exposes header and button semantics on HorizontalSectionContainer',
      (tester) async {
        final semantics = tester.ensureSemantics();
        try {
          await tester.pumpWidget(
            _wrap(
              HorizontalSectionContainer(
                title: 'Listening',
                onTitleTap: () {},
                child: const SizedBox(
                  width: 200,
                  height: 80,
                  child: Text('Body'),
                ),
              ),
            ),
          );

          final node = tester.getSemantics(find.bySemanticsLabel('Listening'));
          expect(node.flagsCollection.isHeader, isTrue);
          expect(node.flagsCollection.isButton, isTrue);
        } finally {
          semantics.dispose();
        }
      },
    );

    testWidgets(
      'exposes and invokes SemanticsAction.tap on HorizontalSectionContainer and VerticalSectionContainer when onTitleTap is set',
      (tester) async {
        final semantics = tester.ensureSemantics();
        try {
          var horizontalTaps = 0;
          await tester.pumpWidget(
            _wrap(
              HorizontalSectionContainer(
                title: 'Listening',
                onTitleTap: () => horizontalTaps++,
                child: const SizedBox(
                  width: 200,
                  height: 80,
                  child: Text('Body'),
                ),
              ),
            ),
          );

          final horizontalNode = tester.getSemantics(
            find.bySemanticsLabel('Listening'),
          );
          expect(
            horizontalNode.getSemanticsData().hasAction(SemanticsAction.tap),
            isTrue,
          );
          tester.semantics.tap(find.semantics.byLabel('Listening'));
          await tester.pump();
          expect(horizontalTaps, 1);

          var verticalTaps = 0;
          await tester.pumpWidget(
            _wrap(
              VerticalSectionContainer(
                title: 'Activity',
                onTitleTap: () => verticalTaps++,
                child: const SizedBox(
                  width: 200,
                  height: 120,
                  child: Text('Body'),
                ),
              ),
            ),
          );

          final verticalNode = tester.getSemantics(
            find.bySemanticsLabel('Activity'),
          );
          expect(verticalNode.flagsCollection.isHeader, isTrue);
          expect(verticalNode.flagsCollection.isButton, isTrue);
          expect(
            verticalNode.getSemanticsData().hasAction(SemanticsAction.tap),
            isTrue,
          );
          tester.semantics.tap(find.semantics.byLabel('Activity'));
          await tester.pump();
          expect(verticalTaps, 1);

          await tester.pumpWidget(
            _wrap(
              const VerticalSectionContainer(
                title: 'Static',
                child: SizedBox(
                  width: 200,
                  height: 120,
                  child: Text('Body'),
                ),
              ),
            ),
          );

          final staticNode = tester.getSemantics(
            find.bySemanticsLabel('Static'),
          );
          expect(
            staticNode.getSemanticsData().hasAction(SemanticsAction.tap),
            isFalse,
          );
        } finally {
          semantics.dispose();
        }
      },
    );

    testWidgets(
      'announces CJK vertical title as a single header semantic node',
      (tester) async {
        const cjkTitle = '\u6b4c\u66f2';
        final semantics = tester.ensureSemantics();
        try {
          await tester.pumpWidget(
            _wrap(
              const VerticalSectionContainer(
                title: cjkTitle,
                child: SizedBox(
                  width: 240,
                  height: 140,
                  child: Text('CJK body'),
                ),
              ),
            ),
          );

          final titleFinder = find.bySemanticsLabel(cjkTitle);
          expect(titleFinder, findsOneWidget);
          final node = tester.getSemantics(titleFinder);
          expect(node.flagsCollection.isHeader, isTrue);
          expect(node.flagsCollection.isButton, isFalse);
          expect(find.bySemanticsLabel('\u6b4c'), findsNothing);
          expect(find.bySemanticsLabel('\u66f2'), findsNothing);
        } finally {
          semantics.dispose();
        }
      },
    );

    testWidgets(
      'mirrors watermark and content horizontally in RTL mode',
      (tester) async {
        const bodyKey = Key('rtl-body');

        await tester.pumpWidget(
          _wrap(
            const VerticalSectionContainer(
              title: 'Activity',
              child: SizedBox(
                key: bodyKey,
                width: 200,
                height: 140,
                child: Text('LTR body'),
              ),
            ),
            textDirection: TextDirection.ltr,
          ),
        );

        final ltrWatermarkRect = tester.getRect(find.byType(RotatedBox));
        final ltrBodyRect = tester.getRect(find.byKey(bodyKey));
        expect(ltrWatermarkRect.left, lessThan(ltrBodyRect.left));

        await tester.pumpWidget(
          _wrap(
            const VerticalSectionContainer(
              title: 'Activity',
              child: SizedBox(
                key: bodyKey,
                width: 200,
                height: 140,
                child: Text('RTL body'),
              ),
            ),
            textDirection: TextDirection.rtl,
          ),
        );

        final rtlWatermarkRect = tester.getRect(find.byType(RotatedBox));
        final rtlBodyRect = tester.getRect(find.byKey(bodyKey));
        expect(rtlWatermarkRect.left, greaterThan(rtlBodyRect.left));
        expect(rtlWatermarkRect.right, greaterThan(rtlBodyRect.right));
      },
    );

    testWidgets(
      'section containers apply title opacity via text color with zero OpacityLayer',
      (tester) async {
        int countSubOpacityLayers(Layer? layer) {
          if (layer == null) return 0;
          var count =
              layer is OpacityLayer && (layer.alpha ?? 255) < 255 ? 1 : 0;
          if (layer is ContainerLayer) {
            var child = layer.firstChild;
            while (child != null) {
              count += countSubOpacityLayers(child);
              child = child.nextSibling;
            }
          }
          return count;
        }

        const baseColor = Color(0xFFFFFFFF);
        await tester.pumpWidget(
          _wrap(
            Column(
              children: [
                const HorizontalSectionContainer(
                  title: 'Static',
                  titleStyle: TextStyle(color: baseColor),
                  child: SizedBox(width: 100, height: 40),
                ),
                HorizontalSectionContainer(
                  title: 'Clickable',
                  titleStyle: const TextStyle(color: baseColor),
                  onTitleTap: () {},
                  child: const SizedBox(width: 100, height: 40),
                ),
                const VerticalSectionContainer(
                  title: 'Vertical',
                  titleStyle: TextStyle(color: baseColor),
                  child: SizedBox(width: 100, height: 80),
                ),
              ],
            ),
          ),
        );
        await tester.pump();

        expect(
          countSubOpacityLayers(
            RendererBinding.instance.renderViews.first.debugLayer,
          ),
          0,
        );
        expect(find.byType(Opacity), findsNothing);
        expect(find.byType(AnimatedOpacity), findsNothing);

        final staticText = tester.widget<Text>(find.text('Static'));
        final clickableText = tester.widget<Text>(find.text('Clickable'));
        final verticalText = tester.widget<Text>(find.text('VERTICAL'));

        expect(
          staticText.style?.color?.a,
          closeTo(HorizontalSectionContainer.defaultTitleOpacity, 1e-4),
        );
        expect(
          clickableText.style?.color?.a,
          closeTo(HorizontalSectionContainer.defaultTitleOpacity, 1e-4),
        );
        expect(
          verticalText.style?.color?.a,
          closeTo(VerticalSectionContainer.defaultTitleOpacity, 1e-4),
        );
      },
    );
  });
}
