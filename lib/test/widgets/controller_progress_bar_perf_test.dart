import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/status.dart';
import '../../providers/visualizer_lab.dart';
import '../../widgets/playback_controller/conrtoller_progress_bar.dart';
import '../../widgets/playback_controller/constants/controller_items.dart';
import '../../widgets/playback_controller/fft_visualize.dart';
import '../../widgets/tile/utils/flip_grid_painter.dart';

class _Controller extends ChangeNotifier implements PlaybackControllerProvider {
  @override
  List<ControllerEntry> availableEntries(BuildContext context) => const [];

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Responsive extends ChangeNotifier implements ResponsiveProvider {
  @override
  bool smallerOrEqualTo(DeviceType type, [bool strictOrientation = true]) =>
      false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Lab extends ChangeNotifier implements VisualizerLabProvider {
  @override
  bool get enabled => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void _scalarSmoothReference(
  List<double> current,
  List<double> target,
  double framesAt60Hz, {
  bool mild = false,
}) {
  final step = spectrumStep(
    mild ? kMildSpectrumLerp : kSpectrumLerp,
    framesAt60Hz,
  );
  final count = math.min(current.length, target.length);
  for (int i = 0; i < count; i++) {
    current[i] = current[i] + (target[i] - current[i]) * step;
  }
}

void main() {
  testWidgets(
    'ControllerProgressBar sub-1% progress updates trigger zero semantics '
    'updates and zero parent relayouts',
    (tester) async {
      final messages =
          StreamController<RustSignalPack<PlaybackStatus>>.broadcast(
            sync: true,
          );
      addTearDown(messages.close);
      final status = PlaybackStatusProvider(statusStream: messages.stream);
      addTearDown(status.dispose);

      var parentLayouts = 0;
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: status),
            ChangeNotifierProvider<ResponsiveProvider>(
              create: (_) => _Responsive(),
            ),
            ChangeNotifierProvider<PlaybackControllerProvider>(
              create: (_) => _Controller(),
            ),
            ChangeNotifierProvider<VisualizerLabProvider>(
              create: (_) => _Lab(),
            ),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Center(
              child: SizedBox(
                width: 360,
                height: 120,
                child: LayoutBuilder(
                  builder: (_, constraints) {
                    parentLayouts += 1;
                    return const ControllerProgressBar(item: null);
                  },
                ),
              ),
            ),
          ),
        ),
      );

      final semanticsHandle = tester.ensureSemantics();
      try {
        void sendProgress(double pct, double seconds) {
          messages.add(
            RustSignalPack(
              PlaybackStatus(
                sessionId: 'local',
                state: PlaybackState.playing,
                progressSeconds: seconds,
                progressPercentage: pct,
                duration: 200,
                playbackMode: PlaybackMode.sequential,
                ready: true,
                buffering: false,
                libPath: '/music',
              ),
              Uint8List(0),
            ),
          );
        }

        sendProgress(0.200, 40.0);
        await tester.pump();
        tester.binding.rootPipelineOwner.flushSemantics();

        final initialLayouts = parentLayouts;
        final semanticsFinder = find.ancestor(
          of: find.byType(ControllerProgressSlider),
          matching: find.byWidgetPredicate(
            (w) => w is Semantics && w.properties.slider == true,
          ),
        );
        final semanticsRenderObject = tester.renderObject(semanticsFinder);
        final initialSemanticsWidget = tester.widget(semanticsFinder);
        final sliderElement = tester.element(
          find.byType(ControllerProgressSlider),
        );
        final sliderRenderObject = sliderElement.findRenderObject()!;
        expect(semanticsRenderObject.debugNeedsSemanticsUpdate, isFalse);

        // Send 10 Hz sub-1% progress updates (all round to 20%).
        for (var i = 1; i <= 4; i++) {
          sendProgress(0.200 + i * 0.001, 40.0 + i * 0.2);
          tester.binding.buildOwner!.buildScope(
            tester.binding.rootElement!,
          );
          expect(
            identical(tester.widget(semanticsFinder), initialSemanticsWidget),
            isTrue,
            reason: 'progress update $i must not rebuild slider semantics',
          );
          expect(
            semanticsRenderObject.debugNeedsSemanticsUpdate,
            isFalse,
            reason: 'progress update $i must not mark slider semantics dirty',
          );
          expect(
            sliderRenderObject.debugNeedsLayout,
            isFalse,
            reason: 'progress update $i must not relayout slider',
          );
          await tester.pump();
        }

        expect(parentLayouts, initialLayouts);
        expect(find.byType(Slider), findsNothing);
        expect(find.byType(ControllerProgressSlider), findsOneWidget);

        final semanticsNode = tester.getSemantics(
          find.byType(ControllerProgressSlider),
        );
        expect(semanticsNode.value, '20%');
        expect(semanticsNode.increasedValue, '25%');
        expect(semanticsNode.decreasedValue, '15%');
        expect(
          semanticsNode.getSemanticsData().hasAction(SemanticsAction.increase),
          isTrue,
        );
        expect(
          semanticsNode.getSemanticsData().hasAction(SemanticsAction.decrease),
          isTrue,
        );
      } finally {
        semanticsHandle.dispose();
      }
    },
  );

  testWidgets(
    'ControllerProgressSlider handles tap, drag, RTL, and disabled state',
    (tester) async {
      final events = <String>[];
      double? lastValue;

      Widget wrap({
        required double value,
        required ValueChanged<double>? onChanged,
        TextDirection direction = TextDirection.ltr,
      }) {
        return FluentApp(
          home: Directionality(
            textDirection: direction,
            child: Center(
              child: SizedBox(
                width: 220, // 200px active track after 10px padding each side
                child: ControllerProgressSlider(
                  value: value,
                  onChanged: onChanged,
                  onChangeStart: (v) => events.add('start:${v.round()}'),
                  onChangeEnd: (v) => events.add('end:${v.round()}'),
                ),
              ),
            ),
          ),
        );
      }

      await tester.pumpWidget(
        wrap(
          value: 25,
          onChanged: (v) {
            lastValue = v;
            events.add('change:${v.round()}');
          },
        ),
      );

      final box = tester.getRect(find.byType(ControllerProgressSlider));
      expect(box.height, 20.0);

      // Tap at midpoint (dx = 110 -> 50%).
      await tester.tapAt(box.center);
      await tester.pump();
      expect(lastValue, closeTo(50.0, 0.5));
      expect(events, ['start:25', 'change:50', 'end:50']);

      // Drag from 25% (dx=60) to 75% (dx=160).
      events.clear();
      final gesture = await tester.startGesture(
        Offset(box.left + 60, box.center.dy),
      );
      await gesture.moveTo(Offset(box.left + 160, box.center.dy));
      await gesture.up();
      await tester.pump();
      expect(lastValue, closeTo(75.0, 1.0));
      expect(events.first, 'start:50');
      expect(events.last, 'end:75');

      // Disabled ignores taps and drags.
      events.clear();
      lastValue = null;
      await tester.pumpWidget(wrap(value: 40, onChanged: null));
      await tester.tapAt(box.center);
      await tester.pump();
      await tester.drag(
        find.byType(ControllerProgressSlider),
        const Offset(50, 0),
      );
      await tester.pump();
      expect(lastValue, isNull);
      expect(events, isEmpty);

      // RTL mirrors coordinate mapping (dx = 160 -> 25%).
      await tester.pumpWidget(
        wrap(
          value: 50,
          direction: TextDirection.rtl,
          onChanged: (v) => lastValue = v,
        ),
      );
      await tester.tapAt(Offset(box.left + 160, box.center.dy));
      await tester.pump();
      expect(lastValue, closeTo(25.0, 0.5));
    },
  );

  test(
    'smoothSpectrumBars SIMD Float32List matches scalar reference within 1e-6',
    () {
      const lengths = [0, 1, 2, 3, 4, 5, 7, 8, 15, 63, 64, 512, 513];
      for (final length in lengths) {
        final curData = List<double>.generate(
          length,
          (i) => (i * 0.037) % 1.0,
        );
        final tgtData = List<double>.generate(
          length,
          (i) => ((i * 0.113) + 0.25) % 1.0,
        );

        for (final mild in const [false, true]) {
          for (final frames in const [0.5, 1.0, 2.0]) {
            final curSimd = Float32List.fromList(curData);
            final tgtSimd = Float32List.fromList(tgtData);
            final expected = List<double>.from(curSimd);

            final changed = smoothSpectrumBars(
              curSimd,
              tgtSimd,
              frames,
              mild: mild,
            );
            _scalarSmoothReference(expected, tgtSimd, frames, mild: mild);

            expect(changed, length > 0);
            for (int i = 0; i < length; i++) {
              expect(
                (curSimd[i] - expected[i]).abs(),
                lessThanOrEqualTo(1e-6),
                reason: 'len=$length mild=$mild frames=$frames i=$i',
              );
            }
          }
        }
      }

      // Unaligned Float32List sublist view still produces exact output.
      final backingCur = Float32List.fromList(
        List<double>.generate(10, (i) => i * 0.1),
      );
      final backingTgt = Float32List.fromList(
        List<double>.generate(10, (i) => 1.0 - i * 0.1),
      );
      final subCur = Float32List.sublistView(backingCur, 1, 9);
      final subTgt = Float32List.sublistView(backingTgt, 1, 9);
      final expectedSub = List<double>.from(subCur);
      expect(smoothSpectrumBars(subCur, subTgt, 1.0), isTrue);
      _scalarSmoothReference(expectedSub, subTgt, 1.0);
      for (int i = 0; i < subCur.length; i++) {
        expect((subCur[i] - expectedSub[i]).abs(), lessThanOrEqualTo(1e-6));
      }

      // Steady state returns false.
      final steady = Float32List.fromList(const [0.0, 0.25, 0.5, 0.75, 1.0]);
      final steadyCopy = Float32List.fromList(steady);
      expect(smoothSpectrumBars(steady, steadyCopy, 1.0), isFalse);
    },
  );

  test('animated CustomPainters never trigger semantics rebuilds', () {
    final bars = FFTBars();
    addTearDown(bars.dispose);
    final fftA = FFTPainter(bars, const Color(0xFFFFFFFF), null);
    final fftB = FFTPainter(bars, const Color(0xFF000000), null);
    expect(fftA.shouldRebuildSemantics(fftB), isFalse);

    final flipA = FlipGridPainter(
      const [null],
      rotates: const [0.0],
      fallbackColors: const [Color(0xFFFFFFFF)],
      gridCount: 1,
    );
    final flipB = FlipGridPainter(
      const [null],
      rotates: const [1.0],
      fallbackColors: const [Color(0xFF000000)],
      gridCount: 1,
    );
    expect(flipA.shouldRebuildSemantics(flipB), isFalse);
  });
}
