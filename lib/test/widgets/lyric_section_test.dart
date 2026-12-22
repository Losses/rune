import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../bindings/bindings.dart';
import '../../providers/request_capabilities.dart';
import '../../screens/lyrics/widgets/lyric_line.dart';
import '../../screens/lyrics/widgets/lyric_section.dart';
import '../../screens/lyrics/widgets/simple_lyric_section.dart';

class _LegacyClipper extends CustomClipper<Rect> {
  final double progress;
  const _LegacyClipper(this.progress);

  @override
  Rect getClip(Size size) =>
      Rect.fromLTWH(0.0, 0.0, size.width * progress, size.height);

  @override
  bool shouldReclip(_LegacyClipper oldClipper) =>
      oldClipper.progress != progress;
}

Widget _legacyLyricSection({
  required String content,
  required double fontSize,
  required double progress,
  required List<Shadow>? shadows,
}) {
  return Stack(
    children: [
      Text(
        content,
        style: TextStyle(
          fontSize: fontSize,
          fontWeight: FontWeight.w600,
          color: Colors.white.withAlpha(160),
        ),
      ),
      ClipRect(
        clipper: _LegacyClipper(progress),
        child: RepaintBoundary(
          child: Text(
            content,
            style: TextStyle(
              fontSize: fontSize,
              fontWeight: FontWeight.w600,
              color: Colors.white.withAlpha(255),
              shadows: shadows,
            ),
          ),
        ),
      ),
    ],
  );
}

Future<int> _captureMaxChannelDiff(
  WidgetTester tester,
  GlobalKey keyA,
  GlobalKey keyB,
) async {
  return (await tester.runAsync(() async {
    final boundaryA =
        keyA.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    final boundaryB =
        keyB.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    final ui.Image imgA = await boundaryA.toImage(pixelRatio: 2.0);
    final ui.Image imgB = await boundaryB.toImage(pixelRatio: 2.0);
    try {
      final bytesA = (await imgA.toByteData(format: ui.ImageByteFormat.rawRgba))!
          .buffer
          .asUint8List();
      final bytesB = (await imgB.toByteData(format: ui.ImageByteFormat.rawRgba))!
          .buffer
          .asUint8List();
      expect(bytesA.length, bytesB.length);
      int maxDiff = 0;
      for (int i = 0; i < bytesA.length; i++) {
        final diff = (bytesA[i] - bytesB[i]).abs();
        if (diff > maxDiff) maxDiff = diff;
      }
      return maxDiff;
    } finally {
      imgA.dispose();
      imgB.dispose();
    }
  }))!;
}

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

      // At t = 0.0, all three words are either unstarted ('before', 'active')
      // or finished ('finished'), so none mounts ClipRect or a per-word
      // RepaintBoundary.
      for (final keyName in ['before', 'active', 'finished']) {
        expect(
          find.descendant(
            of: find.byKey(ValueKey(keyName)),
            matching: find.byType(ClipRect),
          ),
          findsNothing,
          reason: '$keyName should omit ClipRect at t=0.0',
        );
        expect(
          find.descendant(
            of: find.byKey(ValueKey(keyName)),
            matching: find.byType(RepaintBoundary),
          ),
          findsNothing,
          reason: '$keyName should omit RepaintBoundary at t=0.0',
        );
      }

      // Advance into 'active' word so it transitions unstarted -> partial.
      time.value = 0.2;
      await tester.pump();

      final activeClip = tester.renderObject<RenderClipRect>(
        find.descendant(
          of: find.byKey(const ValueKey('active')),
          matching: find.byType(ClipRect),
        ),
      );
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('active')),
          matching: find.byType(RepaintBoundary),
        ),
        findsOneWidget,
      );

      final beforeBase = tester.widgetList<Text>(find.text('Later')).first;
      final activeBase = tester.widgetList<Text>(find.text('Now')).first;
      final finishedBase = tester.widgetList<Text>(find.text('Done')).first;

      for (final t in [0.5, 0.8]) {
        time.value = t;
        await tester.pump();
        // Neither base text nor highlight text rebuilds on sweep ticks.
        expect(
          identical(
            tester.widgetList<Text>(find.text('Later')).first,
            beforeBase,
          ),
          isTrue,
        );
        expect(
          identical(
            tester.widgetList<Text>(find.text('Now')).first,
            activeBase,
          ),
          isTrue,
        );
        expect(
          identical(
            tester.widgetList<Text>(find.text('Done')).first,
            finishedBase,
          ),
          isTrue,
        );
      }

      // Clamped clip rectangle matches exact word progress for partial word.
      expect(
        (activeClip.clipper as CustomClipper<Rect>).getClip(activeClip.size),
        Rect.fromLTWH(0, 0, activeClip.size.width * 0.8, activeClip.size.height),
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

      // Only the partial word ('One ') mounts ClipRect + per-word
      // RepaintBoundary; the unstarted word ('Two') omits both.
      expect(
        find.descendant(
          of: find.byType(ClipRect),
          matching: find.byType(RepaintBoundary),
        ),
        findsOneWidget,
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

  test('LyricSection.cachedShadowsForBlur caches 0.25-quantized steps and last transient float', () {
    final q1 = LyricSection.cachedShadowsForBlur(2.5);
    final q2 = LyricSection.cachedShadowsForBlur(2.5);
    expect(identical(q1, q2), isTrue);
    expect(q1!.single.blurRadius, 5.0);

    final t1 = LyricSection.cachedShadowsForBlur(1.137);
    final t2 = LyricSection.cachedShadowsForBlur(1.137);
    expect(identical(t1, t2), isTrue);
    expect(t1!.single.blurRadius, closeTo(2.274, 1e-12));

    final t3 = LyricSection.cachedShadowsForBlur(1.241);
    expect(identical(t1, t3), isFalse);
    expect(t3!.single.blurRadius, closeTo(2.482, 1e-12));
    final t4 = LyricSection.cachedShadowsForBlur(1.241);
    expect(identical(t3, t4), isTrue);

    expect(LyricSection.cachedShadowsForBlur(0.0), isNull);
  });

  testWidgets(
    'LyricSection 3-state sweep achieves maxChannelDiff == 0 vs legacy ClipRect stack',
    (tester) async {
      final shadows = LyricSection.cachedShadowsForBlur(5.0);
      const section = LyricContentLineSection(
        startTime: 0,
        endTime: 1000,
        content: 'Hello World',
      );
      final states = <(String name, double time, double progress, int expectedClipRects)>[
        ('unstarted', -100.0, 0.0, 0),
        ('partial', 500.0, 0.5, 1),
        ('finished', 1500.0, 1.0, 0),
      ];

      for (final (name, t, progress, expectedClipRects) in states) {
        final time = ValueNotifier<double>(t);
        addTearDown(time.dispose);
        final keyNew = GlobalKey();
        final keyLegacy = GlobalKey();

        await tester.pumpWidget(
          _wrap(
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                ColoredBox(
                  color: const Color(0xFF1A1A1A),
                  child: RepaintBoundary(
                    key: keyNew,
                    child: LyricSection(
                      section: section,
                      interpolatedTime: time,
                      isActive: true,
                      isPassed: false,
                      fontSize: 32.0,
                      glowAnimation: const AlwaysStoppedAnimation<double>(5.0),
                    ),
                  ),
                ),
                ColoredBox(
                  color: const Color(0xFF1A1A1A),
                  child: RepaintBoundary(
                    key: keyLegacy,
                    child: _legacyLyricSection(
                      content: section.content,
                      fontSize: 32.0,
                      progress: progress,
                      shadows: shadows,
                    ),
                  ),
                ),
              ],
            ),
          ),
        );
        await tester.pump();

        expect(
          find.descendant(
            of: find.byKey(keyNew),
            matching: find.byType(ClipRect),
          ),
          findsNWidgets(expectedClipRects),
          reason: '$name ClipRect count',
        );
        expect(
          find.descendant(
            of: find.byKey(keyNew),
            matching: find.byType(RepaintBoundary),
          ),
          findsNWidgets(expectedClipRects),
          reason: '$name per-word RepaintBoundary count',
        );

        final maxDiff = await _captureMaxChannelDiff(tester, keyNew, keyLegacy);
        // ignore: avoid_print
        print('PIXEL_PARITY_$name=$maxDiff');
        expect(maxDiff, 0, reason: '$name maxChannelDiff must be 0');
      }
    },
  );

  testWidgets(
    'SimpleLyricSection uses hoisted fontSize without requiring ResponsiveProvider',
    (tester) async {
      await tester.pumpWidget(
        _wrap(
          const SimpleLyricSection(
            section: LyricContentLineSection(
              startTime: 0,
              endTime: 1000,
              content: 'Static',
            ),
            isPassed: false,
            fontSize: 28.0,
          ),
        ),
      );

      final text = tester.widget<Text>(find.text('Static'));
      expect(text.style?.fontSize, 28.0);
      expect(text.style?.color, Colors.white.withAlpha(160));
    },
  );

  test(
    'LyricLine.calculateTargetBlur matches legacy quantized blur across edge timestamps',
    () {
      double legacyBlur({
        required bool isActive,
        required bool isPassed,
        required int startTime,
        required int endTime,
        required int currentTimeMilliseconds,
      }) {
        if (isActive) return 0.0;
        final timeDiff = isPassed
            ? currentTimeMilliseconds - endTime
            : startTime - currentTimeMilliseconds;
        const maxTimeDiff = 5000.0;
        if (timeDiff <= 0) return 0.0;
        if (timeDiff >= maxTimeDiff) return 3.0;
        final blur = (timeDiff / maxTimeDiff) * 3.0;
        return (blur * 4).round() / 4;
      }

      for (final ct in [0, 500, 1000, 1416, 1417, 2500, 5999, 6000, 9000, 12000]) {
        for (final isPassed in [false, true]) {
          for (final isActive in [false, true]) {
            expect(
              LyricLine.calculateTargetBlur(
                isActive: isActive,
                isPassed: isPassed,
                startTime: 6000,
                endTime: 7000,
                currentTimeMilliseconds: ct,
              ),
              legacyBlur(
                isActive: isActive,
                isPassed: isPassed,
                startTime: 6000,
                endTime: 7000,
                currentTimeMilliseconds: ct,
              ),
              reason: 'ct=$ct isPassed=$isPassed isActive=$isActive',
            );
          }
        }
      }
    },
  );
}
