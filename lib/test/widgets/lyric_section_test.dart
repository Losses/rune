import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../bindings/bindings.dart';
import '../../providers/request_capabilities.dart';
import '../../screens/lyrics/widgets/lyric_line.dart';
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

  testWidgets(
    'LyricLine shares one glow animation, settles to AlwaysStoppedAnimation, clears blur animation, and keeps per-word RepaintBoundary',
    (tester) async {
      final time = ValueNotifier<double>(500.0);
      addTearDown(time.dispose);

      const sections = [
        LyricContentLineSection(startTime: 0, endTime: 1000, content: 'One '),
        LyricContentLineSection(startTime: 1000, endTime: 2000, content: 'Two'),
      ];

      await tester.pumpWidget(
        _wrap(
          LyricLine(
            sections: sections,
            currentTimeMilliseconds: 500,
            interpolatedTime: time,
            isActive: true,
            isPassed: false,
            isStatic: false,
            seekCapability: const RequestCapabilityAvailable(),
            sectionFontSize: 32.0,
          ),
        ),
      );

      // While animating in, both sections share the exact same glow Animation.
      final activeSections = tester
          .widgetList<LyricSection>(find.byType(LyricSection))
          .toList();
      expect(activeSections.length, 2);
      expect(activeSections[0].glowAnimation, isNotNull);
      expect(
        identical(activeSections[0].glowAnimation, activeSections[1].glowAnimation),
        isTrue,
      );
      expect(
        activeSections[0].glowAnimation,
        isNot(isA<AlwaysStoppedAnimation<double>>()),
      );

      // Per-word RepaintBoundary inside ClipRect (_ProgressHighlight) is intact.
      expect(
        find.descendant(
          of: find.byType(ClipRect),
          matching: find.byType(RepaintBoundary),
        ),
        findsNWidgets(2),
      );

      // After 600ms, the glow animation settles to AlwaysStoppedAnimation(5.0)
      // and per-word AnimatedBuilder is skipped.
      await tester.pump(const Duration(milliseconds: 600));
      final settledSections = tester
          .widgetList<LyricSection>(find.byType(LyricSection))
          .toList();
      expect(
        settledSections[0].glowAnimation,
        isA<AlwaysStoppedAnimation<double>>(),
      );
      expect(settledSections[0].glowAnimation!.value, 5.0);
      expect(
        find.descendant(
          of: find.byType(LyricSection),
          matching: find.byType(AnimatedBuilder),
        ),
        findsNothing,
      );

      // Transition to inactive far past end time so blur animates to 3.0 and then settles.
      await tester.pumpWidget(
        _wrap(
          LyricLine(
            sections: sections,
            currentTimeMilliseconds: 10000,
            interpolatedTime: time,
            isActive: false,
            isPassed: true,
            isStatic: false,
            seekCapability: const RequestCapabilityAvailable(),
            sectionFontSize: 32.0,
          ),
        ),
      );
      await tester.pump(const Duration(milliseconds: 100));
      expect(
        find.descendant(
          of: find.byType(LyricLine),
          matching: find.byType(AnimatedBuilder),
        ),
        findsWidgets,
      );

      // After 600ms, both glow and blur animations settle cleanly.
      await tester.pump(const Duration(milliseconds: 600));
      final inactiveSections = tester
          .widgetList<LyricSection>(find.byType(LyricSection))
          .toList();
      expect(
        inactiveSections[0].glowAnimation,
        isA<AlwaysStoppedAnimation<double>>(),
      );
      expect(inactiveSections[0].glowAnimation!.value, 0.0);
      // Settled line keeps its ImageFiltered blur without an active AnimatedBuilder.
      expect(find.byType(ImageFiltered), findsOneWidget);
      // RepaintBoundary sits inside ImageFiltered so blur/fade animations do
      // not invalidate the text subtree boundary.
      expect(
        find.descendant(
          of: find.byType(ImageFiltered),
          matching: find.byType(RepaintBoundary),
        ),
        findsWidgets,
      );
      expect(
        find.descendant(
          of: find.byType(LyricLine),
          matching: find.byType(AnimatedBuilder),
        ),
        findsNothing,
      );
    },
  );

  test('LyricSection.cachedShadowsForBlur caches 0.25-quantized steps only', () {
    final q1 = LyricSection.cachedShadowsForBlur(2.5);
    final q2 = LyricSection.cachedShadowsForBlur(2.5);
    expect(identical(q1, q2), isTrue);
    expect(q1!.single.blurRadius, 5.0);

    final u1 = LyricSection.cachedShadowsForBlur(2.37);
    final u2 = LyricSection.cachedShadowsForBlur(2.37);
    expect(identical(u1, u2), isFalse);
    expect(u1!.single.blurRadius, closeTo(4.74, 1e-12));
    expect(LyricSection.cachedShadowsForBlur(0.0), isNull);
  });
}
