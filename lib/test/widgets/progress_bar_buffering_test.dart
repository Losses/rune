import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/widgets/playback_controller/conrtoller_progress_bar.dart';

final _darkTheme = FluentThemeData.dark();
final _lightTheme = FluentThemeData.light();

Widget _wrapSlider({
  required Widget child,
  Brightness brightness = Brightness.dark,
  TextDirection textDirection = TextDirection.ltr,
  bool disableAnimations = false,
  Locale locale = const Locale('en'),
}) {
  return FluentApp(
    locale: locale,
    localizationsDelegates: AppLocalizations.localizationsDelegates,
    supportedLocales: AppLocalizations.supportedLocales,
    theme: brightness == Brightness.dark ? _darkTheme : _lightTheme,
    home: Builder(
      builder: (context) => MediaQuery(
        data: MediaQuery.of(context).copyWith(
          disableAnimations: disableAnimations,
          platformBrightness: brightness,
        ),
        child: Directionality(
          textDirection: textDirection,
          child: Center(
            child: SizedBox(width: 240, height: 32, child: child),
          ),
        ),
      ),
    ),
  );
}

Future<List<int>> _capturePixels(
  WidgetTester tester,
  GlobalKey boundaryKey,
) async {
  final boundary =
      boundaryKey.currentContext!.findRenderObject()! as RenderRepaintBoundary;
  final image = await tester.runAsync(() async {
    final img = await boundary.toImage(pixelRatio: 1.0);
    final data = await img.toByteData(format: ui.ImageByteFormat.rawRgba);
    img.dispose();
    return data!.buffer.asUint8List().toList();
  });
  return image!;
}

bool _hasPixelDiff(List<int> a, List<int> b) {
  if (a.length != b.length) return true;
  for (var i = 0; i < a.length; i++) {
    if (a[i] != b[i]) return true;
  }
  return false;
}

void main() {
  testWidgets(
    'isBuffering true paints diagonal stripes and animates when motion enabled',
    (tester) async {
      final key = GlobalKey();
      await tester.pumpWidget(
        _wrapSlider(
          child: RepaintBoundary(
            key: key,
            child: ControllerProgressSlider(
              value: 40,
              isBuffering: false,
              onChanged: (_) {},
            ),
          ),
        ),
      );
      await tester.pump();
      final idlePixels = await _capturePixels(tester, key);

      await tester.pumpWidget(
        _wrapSlider(
          child: RepaintBoundary(
            key: key,
            child: ControllerProgressSlider(
              value: 40,
              isBuffering: true,
              onChanged: (_) {},
            ),
          ),
        ),
      );
      await tester.pump();
      final frame0 = await _capturePixels(tester, key);
      expect(_hasPixelDiff(idlePixels, frame0), isTrue);

      await tester.pump(const Duration(milliseconds: 250));
      final frame1 = await _capturePixels(tester, key);
      expect(_hasPixelDiff(frame0, frame1), isTrue);
    },
  );

  testWidgets('isBuffering false stops marquee with zero idle frame callbacks', (
    tester,
  ) async {
    final key = GlobalKey();
    await tester.pumpWidget(
      _wrapSlider(
        child: RepaintBoundary(
          key: key,
          child: ControllerProgressSlider(
            value: 40,
            isBuffering: false,
            onChanged: (_) {},
          ),
        ),
      ),
    );
    await tester.pump();
    final baselineCallbacks = SchedulerBinding.instance.transientCallbackCount;

    await tester.pumpWidget(
      _wrapSlider(
        child: RepaintBoundary(
          key: key,
          child: ControllerProgressSlider(
            value: 40,
            isBuffering: true,
            onChanged: (_) {},
          ),
        ),
      ),
    );
    await tester.pump();
    expect(
      SchedulerBinding.instance.transientCallbackCount,
      greaterThan(baselineCallbacks),
    );

    await tester.pumpWidget(
      _wrapSlider(
        child: RepaintBoundary(
          key: key,
          child: ControllerProgressSlider(
            value: 40,
            isBuffering: false,
            onChanged: (_) {},
          ),
        ),
      ),
    );
    await tester.pump();
    final stoppedFrame0 = await _capturePixels(tester, key);
    expect(
      SchedulerBinding.instance.transientCallbackCount,
      baselineCallbacks,
    );
    await tester.pump(const Duration(milliseconds: 250));
    final stoppedFrame1 = await _capturePixels(tester, key);
    expect(_hasPixelDiff(stoppedFrame0, stoppedFrame1), isFalse);
  });

  testWidgets('disableAnimations renders static stripes without animating', (
    tester,
  ) async {
    final key = GlobalKey();
    await tester.pumpWidget(
      _wrapSlider(
        disableAnimations: true,
        child: RepaintBoundary(
          key: key,
          child: ControllerProgressSlider(
            value: 35,
            isBuffering: false,
            onChanged: (_) {},
          ),
        ),
      ),
    );
    await tester.pump();
    final baselineCallbacks = SchedulerBinding.instance.transientCallbackCount;
    final idlePixels = await _capturePixels(tester, key);

    await tester.pumpWidget(
      _wrapSlider(
        disableAnimations: true,
        child: RepaintBoundary(
          key: key,
          child: ControllerProgressSlider(
            value: 35,
            isBuffering: true,
            onChanged: (_) {},
          ),
        ),
      ),
    );
    await tester.pump();
    final frame0 = await _capturePixels(tester, key);
    expect(_hasPixelDiff(idlePixels, frame0), isTrue);
    expect(
      SchedulerBinding.instance.transientCallbackCount,
      baselineCallbacks,
    );

    await tester.pump(const Duration(milliseconds: 300));
    final frame1 = await _capturePixels(tester, key);
    expect(_hasPixelDiff(frame0, frame1), isFalse);
  });

  testWidgets(
    'ProgressSliderSemantics exposes localized buffering label and keeps actions',
    (tester) async {
      final semanticsHandle = tester.ensureSemantics();
      try {
        final status = PlaybackStatusState(
          state: PlaybackState.playing,
          ready: true,
          buffering: true,
          duration: 100,
          progressSeconds: 42,
          progressPercentage: 0.42,
        );
        await tester.pumpWidget(
          _wrapSlider(
            child: ProgressSliderSemantics(
              sliderValue: 42,
              canAdjust: true,
              seekStatus: status,
              isBuffering: true,
              bufferingLabel: 'Buffering',
              child: const SizedBox(width: 200, height: 20),
            ),
          ),
        );
        final node = tester.getSemantics(find.byType(ProgressSliderSemantics));
        expect(node.value, '42%, Buffering');
        expect(node.increasedValue, '47%');
        expect(node.decreasedValue, '37%');
        expect(
          node.getSemanticsData().hasAction(SemanticsAction.increase),
          isTrue,
        );
        expect(
          node.getSemanticsData().hasAction(SemanticsAction.decrease),
          isTrue,
        );
      } finally {
        semanticsHandle.dispose();
      }
    },
  );

  testWidgets('RTL and Light/Dark themes render buffering stripes cleanly', (
    tester,
  ) async {
    for (final brightness in [Brightness.light, Brightness.dark]) {
      for (final direction in [TextDirection.ltr, TextDirection.rtl]) {
        final key = GlobalKey();
        await tester.pumpWidget(
          _wrapSlider(
            brightness: brightness,
            textDirection: direction,
            disableAnimations: true,
            child: RepaintBoundary(
              key: key,
              child: ControllerProgressSlider(
                value: 30,
                isBuffering: false,
                onChanged: (_) {},
              ),
            ),
          ),
        );
        await tester.pump();
        final idlePixels = await _capturePixels(tester, key);

        await tester.pumpWidget(
          _wrapSlider(
            brightness: brightness,
            textDirection: direction,
            disableAnimations: true,
            child: RepaintBoundary(
              key: key,
              child: ControllerProgressSlider(
                value: 30,
                isBuffering: true,
                onChanged: (_) {},
              ),
            ),
          ),
        );
        await tester.pump();
        final bufferingPixels = await _capturePixels(tester, key);
        expect(
          _hasPixelDiff(idlePixels, bufferingPixels),
          isTrue,
          reason:
              'Expected buffering stripes to differ from idle track for '
              '$brightness / $direction',
        );
        expect(tester.takeException(), isNull);
      }
    }
  });
}
