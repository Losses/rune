import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../bindings/bindings.dart';
import '../../screens/lyrics/widgets/lyric_section.dart';

Widget _wrap(Widget child) {
  return FluentTheme(
    data: FluentThemeData(brightness: Brightness.dark),
    child: Directionality(
      textDirection: TextDirection.ltr,
      child: Center(child: child),
    ),
  );
}

void main() {
  testWidgets(
    'word-timed LyricSection uses paint-only ClipRect and avoids Align widthFactor',
    (tester) async {
      final time = ValueNotifier<double>(0.5);
      addTearDown(time.dispose);

      await tester.pumpWidget(
        _wrap(
          LyricSection(
            section: const LyricContentLineSection(
              startTime: 0,
              endTime: 1,
              content: 'Hello',
            ),
            interpolatedTime: time,
            isActive: true,
            isPassed: false,
            fontSize: 32.0,
          ),
        ),
      );
      await tester.pump(const Duration(milliseconds: 600));

      expect(find.byType(ClipRect), findsOneWidget);
      expect(find.byType(Align), findsNothing);

      final renderClip = tester.renderObject<RenderClipRect>(
        find.byType(ClipRect),
      );
      final clipper = renderClip.clipper as CustomClipper<Rect>;
      final size = renderClip.size;
      expect(size.width, greaterThan(0));

      expect(clipper.getClip(size), Rect.fromLTWH(0, 0, size.width * 0.5, size.height));

      // Glow shadow keeps full blurRadius (blur = 5.0 -> blurRadius = 10.0).
      final texts = tester.widgetList<Text>(find.text('Hello')).toList();
      expect(texts.length, 2);
      expect(texts.last.style?.shadows?.single.blurRadius, 10.0);
    },
  );

  testWidgets(
    'word-timed LyricSection does not rebuild words when interpolatedTime ticks',
    (tester) async {
      final time = ValueNotifier<double>(0.0);
      addTearDown(time.dispose);

      await tester.pumpWidget(
        _wrap(
          Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              LyricSection(
                key: const ValueKey('before'),
                section: const LyricContentLineSection(
                  startTime: 2,
                  endTime: 3,
                  content: 'Later',
                ),
                interpolatedTime: time,
                isActive: true,
                isPassed: false,
                fontSize: 32.0,
              ),
              LyricSection(
                key: const ValueKey('active'),
                section: const LyricContentLineSection(
                  startTime: 0,
                  endTime: 1,
                  content: 'Now',
                ),
                interpolatedTime: time,
                isActive: true,
                isPassed: false,
                fontSize: 32.0,
              ),
              LyricSection(
                key: const ValueKey('finished'),
                section: const LyricContentLineSection(
                  startTime: -2,
                  endTime: -1,
                  content: 'Done',
                ),
                interpolatedTime: time,
                isActive: true,
                isPassed: false,
                fontSize: 32.0,
              ),
            ],
          ),
        ),
      );
      // Finish the 500ms blur-in animation so all words are in steady active state.
      await tester.pump(const Duration(milliseconds: 600));

      final beforeClip = tester.renderObject<RenderClipRect>(
        find.descendant(
          of: find.byKey(const ValueKey('before')),
          matching: find.byType(ClipRect),
        ),
      );
      final activeClip = tester.renderObject<RenderClipRect>(
        find.descendant(
          of: find.byKey(const ValueKey('active')),
          matching: find.byType(ClipRect),
        ),
      );
      final finishedClip = tester.renderObject<RenderClipRect>(
        find.descendant(
          of: find.byKey(const ValueKey('finished')),
          matching: find.byType(ClipRect),
        ),
      );

      final beforeBase = tester
          .widgetList<Text>(find.text('Later'))
          .first;
      final activeBase = tester
          .widgetList<Text>(find.text('Now'))
          .first;
      final finishedBase = tester
          .widgetList<Text>(find.text('Done'))
          .first;

      for (final t in [0.2, 0.5, 0.8]) {
        time.value = t;
        await tester.pump();
        // Neither base text nor highlight text rebuilds on sweep ticks.
        expect(
          identical(tester.widgetList<Text>(find.text('Later')).first, beforeBase),
          isTrue,
        );
        expect(
          identical(tester.widgetList<Text>(find.text('Now')).first, activeBase),
          isTrue,
        );
        expect(
          identical(tester.widgetList<Text>(find.text('Done')).first, finishedBase),
          isTrue,
        );
      }

      // Clamped clip rectangles match exact word progress.
      expect(
        (beforeClip.clipper as CustomClipper<Rect>).getClip(beforeClip.size),
        Rect.fromLTWH(0, 0, 0, beforeClip.size.height),
      );
      expect(
        (activeClip.clipper as CustomClipper<Rect>).getClip(activeClip.size),
        Rect.fromLTWH(0, 0, activeClip.size.width * 0.8, activeClip.size.height),
      );
      expect(
        (finishedClip.clipper as CustomClipper<Rect>).getClip(finishedClip.size),
        Rect.fromLTWH(0, 0, finishedClip.size.width, finishedClip.size.height),
      );
    },
  );
}
