import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../utils/lerp_controller.dart';
import '../../widgets/ax_pressure.dart';
import '../../widgets/ax_reveal/ax_reveal.dart';
import '../../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../../widgets/smooth_horizontal_scroll.dart';

const _item = ValueKey('first tile');

Future<SmoothScrollController> _show(WidgetTester tester) async {
  late SmoothScrollController controller;
  await tester.pumpWidget(
    FluentApp(
      home: SmoothHorizontalScroll(
        builder: (_, scroll) {
          controller = scroll as SmoothScrollController;
          return ListView.builder(
            controller: scroll,
            scrollDirection: Axis.horizontal,
            itemExtent: 200,
            itemCount: 30,
            itemBuilder: (_, i) => AxPressure(
              child: ColoredBox(
                key: i == 0 ? _item : null,
                color: Colors.black,
              ),
            ),
          );
        },
      ),
    ),
  );
  await tester.pumpAndSettle();
  return controller;
}

Future<void> _wheel(WidgetTester tester, Offset delta) async {
  await tester.sendEventToBinding(
    PointerScrollEvent(position: const Offset(70, 75), scrollDelta: delta),
  );
  await tester.pump(const Duration(milliseconds: 16));
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  for (final reduced in [false, true]) {
    testWidgets(
      'a group jump outlives a lazy extent estimate (reduced: $reduced)',
      (tester) async {
        late SmoothScrollController controller;
        await tester.pumpWidget(
          MediaQuery(
            data: MediaQueryData(disableAnimations: reduced),
            child: Directionality(
              textDirection: TextDirection.ltr,
              child: SmoothHorizontalScroll(
                builder: (_, scroll) {
                  controller = scroll as SmoothScrollController;
                  return ListView.builder(
                    controller: scroll,
                    scrollDirection: Axis.horizontal,
                    itemCount: 10,
                    itemBuilder: (_, index) => SizedBox(
                      key: ValueKey(index),
                      width: index < 6 ? 200 : 16000,
                    ),
                  );
                },
              ),
            ),
          ),
        );
        // Only the narrow groups are laid out initially. The first animation
        // step already exceeds the resulting estimate of the whole strip.
        const target = 6 * 200.0 + 16000;
        expect(controller.position.maxScrollExtent, lessThan(target * .1));
        controller.scrollTo(target);
        await tester.pumpAndSettle();
        expect(controller.offset, closeTo(target, .01));
        expect(
          tester.getTopLeft(find.byKey(const ValueKey(7))).dx,
          closeTo(0, .01),
        );
      },
    );
  }

  testWidgets('changing reduced motion updates an attached wheel and spring', (
    tester,
  ) async {
    final dispatcher = tester.binding.platformDispatcher;
    addTearDown(dispatcher.clearAccessibilityFeaturesTestValue);
    final controller = await _show(tester);
    expect(controller.position.physics, isA<BouncingScrollPhysics>());
    await _wheel(tester, const Offset(0, 400));
    dispatcher.accessibilityFeaturesTestValue = const FakeAccessibilityFeatures(
      disableAnimations: true,
    );
    await tester.pumpAndSettle();
    expect(controller.position.physics, isA<ClampingScrollPhysics>());
    final before = controller.offset;
    await _wheel(tester, const Offset(0, 300));
    expect(controller.offset, closeTo(before + 300, .01));
    dispatcher.accessibilityFeaturesTestValue =
        const FakeAccessibilityFeatures();
    await tester.pumpAndSettle();
    expect(controller.position.physics, isA<BouncingScrollPhysics>());
    await _wheel(tester, const Offset(0, 300));
    expect(controller.offset, lessThan(before + 600));
    await tester.pumpAndSettle();
    expect(controller.offset, closeTo(before + 600, .01));
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets('each horizontal wheel delta is consumed only once', (
    tester,
  ) async {
    final controller = await _show(tester);
    final trace = <double>[];
    for (var i = 0; i < 4; i++) {
      await _wheel(tester, const Offset(40, 0));
      trace.add(controller.offset);
    }
    await tester.pumpAndSettle();
    trace.add(controller.offset);
    expect(trace, [40.0, 80.0, 120.0, 160.0, 160.0]);
  });

  testWidgets('a horizontal wheel interrupts a vertical wheel glide', (
    tester,
  ) async {
    final controller = await _show(tester);
    await _wheel(tester, const Offset(0, 350));
    final start = controller.offset;
    expect(start, greaterThan(0));
    expect(start, lessThan(350));
    await _wheel(tester, const Offset(76, 0));
    await tester.pumpAndSettle();
    expect(controller.offset, closeTo(start + 76, .01));
  });

  testWidgets('a direct jump supersedes the pending wheel target', (
    tester,
  ) async {
    final controller = await _show(tester);
    await _wheel(tester, const Offset(0, 400));
    controller.jumpTo(900);
    await tester.pumpAndSettle();
    expect(controller.offset, 900);
  });

  testWidgets('trackpad scroll keeps the hit tile aligned with its row', (
    tester,
  ) async {
    final controller = await _show(tester);
    final pad = await tester.createGesture(kind: PointerDeviceKind.trackpad);
    final at = tester.getCenter(find.byKey(_item));
    await pad.panZoomStart(at);
    await tester.pump();
    final pressed = tester.getTopLeft(find.byKey(_item));
    expect(pressed, Offset.zero);
    await pad.panZoomUpdate(at, pan: const Offset(-60, 0));
    await tester.pump();
    final box = tester.getRect(find.byKey(_item));
    expect(controller.offset, greaterThan(0));
    expect(box.left, closeTo(-controller.offset, .001));
    expect(box.width, closeTo(200, .001));
    await pad.panZoomEnd();
    await tester.pumpAndSettle();
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a finger press can turn into a scroll without tilting the row', (
    tester,
  ) async {
    final controller = await _show(tester);
    final tile = find.byKey(_item);
    final press = await tester.startGesture(const Offset(130, 240));
    await tester.pump();
    expect(tester.getTopLeft(tile), isNot(Offset.zero));
    for (var i = 0; i < 5; i++) {
      await press.moveBy(const Offset(-20, 0));
      await tester.pump(const Duration(milliseconds: 10));
    }
    expect(controller.offset, greaterThan(0));
    final whileDragging = tester.getTopLeft(tile).dx + controller.offset;
    await press.up();
    await tester.pumpAndSettle();
    expect(whileDragging, closeTo(0, .001));
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets('wheel input yields as soon as a trackpad gesture begins', (
    tester,
  ) async {
    final controller = await _show(tester);
    await _wheel(tester, const Offset(0, 500));
    final held = controller.offset;
    final pad = await tester.createGesture(kind: PointerDeviceKind.trackpad);
    const at = Offset(90, 70);
    await pad.panZoomStart(at);
    await tester.pump(const Duration(milliseconds: 50));
    expect(controller.offset, held);
    await pad.panZoomUpdate(at, pan: const Offset(36, 0));
    await tester.pump();
    expect(controller.offset, lessThan(held));
    await pad.panZoomEnd();
    await tester.pumpAndSettle();
    expect(controller.offset, lessThan(held));
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('reversing the wheel cancels the untravelled distance', (
    tester,
  ) async {
    final controller = await _show(tester);
    await _wheel(tester, const Offset(0, 300));
    await _wheel(tester, const Offset(0, 300));
    final start = controller.offset;
    expect(start, greaterThan(40));
    await _wheel(tester, const Offset(0, -40));
    expect(controller.offset, lessThan(start));
    await tester.pumpAndSettle();
    expect(controller.offset, closeTo(start - 40, .01));
  });

  testWidgets('a wheel tick takes over from an edge spring in place', (
    tester,
  ) async {
    final controller = await _show(tester);
    final pad = await tester.createGesture(kind: PointerDeviceKind.trackpad);
    const at = Offset(90, 70);
    await pad.panZoomStart(at);
    await pad.panZoomUpdate(at, pan: const Offset(30, 0));
    await pad.panZoomUpdate(at, pan: const Offset(180, 0));
    await pad.panZoomEnd();
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 32));
    final start = controller.offset;
    expect(start, lessThan(0));
    await _wheel(tester, const Offset(0, 120));
    expect(controller.offset, inInclusiveRange(start, 0.0));
    await tester.pumpAndSettle();
    expect(controller.offset, closeTo(120, .01));
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('keyboard movement takes over before its first animated frame', (
    tester,
  ) async {
    final controller = await _show(tester);
    await _wheel(tester, const Offset(0, 500));
    final done = controller.position.animateTo(
      1200,
      duration: const Duration(milliseconds: 220),
      curve: Curves.easeOutQuint,
    );
    await tester.pumpAndSettle();
    await done;
    expect(controller.offset, 1200);
  });

  testWidgets(
    'resizing the viewport during a wheel glide keeps the new end fixed',
    (tester) async {
      addTearDown(tester.view.reset);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(800, 500);
      final controller = await _show(tester);
      controller.scrollTo(5000);
      await tester.pump(const Duration(milliseconds: 16));
      tester.view.physicalSize = const Size(3000, 500);
      await tester.pump();
      final end = controller.position.maxScrollExtent;
      expect(end, 3000);
      final offsets = <double>[];
      controller.addListener(() => offsets.add(controller.offset));
      await tester.pumpAndSettle();
      expect(offsets, everyElement(lessThanOrEqualTo(end)));
      expect(controller.offset, closeTo(end, .01));
    },
  );

  testWidgets(
    'a horizontal list coasts in range and springs back at the edge',
    (tester) async {
      final controller = await _show(tester);
      final max = controller.position.maxScrollExtent;
      final pad = TestPointer(4, PointerDeviceKind.trackpad);
      const at = Offset(280, 150);
      Future<void> fling() async {
        var time = Duration.zero;
        const step = Duration(milliseconds: 8);
        await tester.sendEventToBinding(pad.panZoomStart(at, timeStamp: time));
        for (var i = 1; i <= 12; i++) {
          time += step;
          await tester.sendEventToBinding(
            pad.panZoomUpdate(at, pan: Offset(-8.0 * i, 0), timeStamp: time),
          );
          await tester.pump(step);
        }
        await tester.sendEventToBinding(pad.panZoomEnd(timeStamp: time + step));
      }

      await fling();
      final lifted = controller.offset;
      await tester.pumpAndSettle(const Duration(milliseconds: 8));
      expect(controller.offset, greaterThan(lifted));
      expect(controller.offset, lessThan(max));
      controller.jumpTo(max - 120);
      final offsets = <double>[];
      controller.addListener(() => offsets.add(controller.offset));
      await fling();
      await tester.pumpAndSettle(const Duration(milliseconds: 8));
      expect(offsets, contains(greaterThan(max)));
      expect(controller.offset, max);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets(
    'matching fast flings stretch both ends equally',
    (tester) async {
      final position = (await _show(tester)).position;
      double peak(double sign) {
        final edge = sign < 0
            ? position.minScrollExtent
            : position.maxScrollExtent;
        final simulation = position.physics.createBallisticSimulation(
          position.copyWith(pixels: edge - sign * 100),
          sign * 16000,
        )!;
        final samples = [
          for (var i = 0; i <= 100; i++) (simulation.x(i * .008) - edge) * sign,
        ];
        expect(samples.last, closeTo(0, .001));
        return samples.reduce((a, b) => a > b ? a : b);
      }

      final leading = peak(-1);
      expect(leading, inExclusiveRange(5.0, 80.0));
      expect(peak(1), closeTo(leading, .01));
    },
    variant: TargetPlatformVariant({TargetPlatform.iOS, TargetPlatform.macOS}),
  );

  testWidgets('a relayout does not cancel a pull or its return', (
    tester,
  ) async {
    final split = ValueNotifier<double>(70);
    addTearDown(split.dispose);
    late ScrollController controller;
    await tester.pumpWidget(
      FluentApp(
        home: SmoothHorizontalScroll(
          builder: (_, scroll) {
            controller = scroll;
            return SingleChildScrollView(
              controller: scroll,
              scrollDirection: Axis.horizontal,
              child: ValueListenableBuilder<double>(
                valueListenable: split,
                builder: (_, width, child) => Row(
                  children: [
                    SizedBox(width: width),
                    SizedBox(width: 835 - width),
                  ],
                ),
              ),
            );
          },
        ),
      ),
    );
    await tester.pumpAndSettle();
    final edge = controller.position.maxScrollExtent;
    final pad = await tester.createGesture(kind: PointerDeviceKind.trackpad);
    const at = Offset(180, 200);
    await pad.panZoomStart(at);
    for (var i = 1; i <= 12; i++) {
      await pad.panZoomUpdate(at, pan: Offset(-13.0 * i, 0));
      await tester.pump(const Duration(milliseconds: 8));
    }
    final held = controller.offset;
    expect(held, greaterThan(edge));
    split.value = 80;
    await tester.pump();
    expect(controller.offset, held);
    await pad.panZoomEnd();
    await tester.pump();
    split.value = 90;
    await tester.pump(const Duration(milliseconds: 48));
    expect(controller.offset, inExclusiveRange(edge, held));
    await tester.pumpAndSettle();
    expect(controller.offset, edge);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('reduced motion keeps the horizontal boundary fixed', (
    tester,
  ) async {
    tester.binding.platformDispatcher.accessibilityFeaturesTestValue =
        const FakeAccessibilityFeatures(disableAnimations: true);
    addTearDown(
      tester.binding.platformDispatcher.clearAccessibilityFeaturesTestValue,
    );
    final controller = await _show(tester);
    final drag = await tester.startGesture(const Offset(120, 70));
    await drag.moveBy(const Offset(30, 0));
    await drag.moveBy(const Offset(90, 0));
    await tester.pump();
    expect(controller.offset, 0);
    await drag.up();
    await tester.pumpAndSettle();
    expect(controller.offset, 0);
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets(
    'enabling reduced motion settles an active overscroll return immediately',
    (tester) async {
      final dispatcher = tester.binding.platformDispatcher;
      addTearDown(dispatcher.clearAccessibilityFeaturesTestValue);
      final controller = await _show(tester);
      final pad = await tester.createGesture(kind: PointerDeviceKind.trackpad);
      const at = Offset(90, 70);
      await pad.panZoomStart(at);
      await pad.panZoomUpdate(at, pan: const Offset(30, 0));
      await pad.panZoomUpdate(at, pan: const Offset(180, 0));
      await pad.panZoomEnd();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));
      expect(controller.offset, lessThan(0));
      dispatcher.accessibilityFeaturesTestValue =
          const FakeAccessibilityFeatures(disableAnimations: true);
      await tester.pump();
      expect(controller.offset, 0);
      expect(controller.position.isScrollingNotifier.value, isFalse);
      await tester.pumpAndSettle();
      expect(controller.offset, 0);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets(
    'overscroll recovery accumulates wheel ticks and still yields to external drag',
    (tester) async {
      final controller = await _show(tester);
      final pad = await tester.createGesture(kind: PointerDeviceKind.trackpad);
      const at = Offset(90, 70);
      await pad.panZoomStart(at);
      await pad.panZoomUpdate(at, pan: const Offset(30, 0));
      await pad.panZoomUpdate(at, pan: const Offset(180, 0));
      await pad.panZoomEnd();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 32));
      expect(controller.offset, lessThan(0));
      await _wheel(tester, const Offset(0, 120));
      await tester.pump(const Duration(milliseconds: 32));
      // Second wheel tick during recovery should accumulate on top of 120.
      await _wheel(tester, const Offset(0, 120));
      await tester.pumpAndSettle();
      expect(controller.offset, closeTo(240, .01));

      // Now overscroll again and interrupt recovery with a genuine external drag.
      controller.jumpTo(0);
      await tester.pump();
      await pad.panZoomStart(at);
      await pad.panZoomUpdate(at, pan: const Offset(30, 0));
      await pad.panZoomUpdate(at, pan: const Offset(180, 0));
      await pad.panZoomEnd();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 32));
      await _wheel(tester, const Offset(0, 200));
      await tester.pump(const Duration(milliseconds: 32));
      final drag = await tester.startGesture(at);
      await drag.moveBy(const Offset(-20, 0));
      await drag.up();
      await tester.pumpAndSettle();
      expect(controller.offset, lessThan(180));
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  test(
    'LerpController smoothing is frame-rate independent across 60/120/144 Hz',
    () {
      (double value, Duration elapsed) runAtFrameInterval(
        Duration step,
        Duration total,
      ) {
        final vsync = _ManualTickerProvider();
        var value = 0.0;
        final controller = LerpController(
          initialValue: 0.0,
          getter: () => value,
          setter: (v) => value = v,
          vsync: vsync,
        );
        addTearDown(controller.dispose);
        controller.lerp(1000.0);
        // Prime _lastElapsed at zero so all refresh rates start from value 0.0.
        vsync.tick(Duration.zero);
        value = 0.0;
        var elapsed = Duration.zero;
        while (elapsed + step <= total) {
          elapsed += step;
          vsync.tick(elapsed);
        }
        return (value, elapsed);
      }

      const total = Duration(milliseconds: 120);
      // 60 Hz: 7 x 16667us = 116.669 ms
      // 120 Hz: 14 x 8333us = 116.662 ms
      // 144 Hz: 17 x 6944us = 118.048 ms
      final (at60, elapsed60) = runAtFrameInterval(
        const Duration(microseconds: 16667),
        total,
      );
      final (at120, elapsed120) = runAtFrameInterval(
        const Duration(microseconds: 8333),
        total,
      );
      final (at144, elapsed144) = runAtFrameInterval(
        const Duration(microseconds: 6944),
        total,
      );

      double expectedAt(Duration elapsed) =>
          1000.0 *
          (1.0 -
              math.exp(
                -(elapsed.inMicroseconds / Duration.microsecondsPerSecond) /
                    0.060,
              ));

      // Each refresh rate matches the analytical exponential curve closely.
      expect(at60, closeTo(expectedAt(elapsed60), 0.1));
      expect(at120, closeTo(expectedAt(elapsed120), 0.1));
      expect(at144, closeTo(expectedAt(elapsed144), 0.1));

      // Tight cross-rate agreement (difference comes only from step quantization).
      expect((at60 - at120).abs(), lessThan(0.5));
      expect((at120 - at144).abs(), lessThan(5.0));
      expect((at60 - at144).abs(), lessThan(5.0));

      // Snappy half-life: >= 50% of target distance covered within 3 frames at 60 Hz (50.001 ms).
      final (halfLifeAt60, _) = runAtFrameInterval(
        const Duration(microseconds: 16667),
        const Duration(milliseconds: 51),
      );
      expect(halfLifeAt60, greaterThanOrEqualTo(500.0));
    },
  );

  test(
    'LerpController reverses immediately mid-glide with zero overshoot',
    () {
      final vsync = _ManualTickerProvider();
      var value = 0.0;
      final controller = LerpController(
        initialValue: 0.0,
        getter: () => value,
        setter: (v) => value = v,
        vsync: vsync,
      );
      addTearDown(controller.dispose);
      controller.lerp(600.0);
      vsync.tick(const Duration(milliseconds: 16));
      vsync.tick(const Duration(milliseconds: 32));
      final beforeReverse = value;
      expect(beforeReverse, greaterThan(0.0));
      expect(beforeReverse, lessThan(600.0));

      final target = beforeReverse - 120.0;
      controller.lerp(target);
      vsync.tick(const Duration(milliseconds: 48));
      expect(value, lessThan(beforeReverse));
      expect(value, greaterThanOrEqualTo(target));

      for (var ms = 64; ms <= 600; ms += 16) {
        vsync.tick(Duration(milliseconds: ms));
        expect(value, greaterThanOrEqualTo(target - 0.001));
      }
      expect(value, closeTo(target, 0.01));
    },
  );

  test(
    'LerpController clamps a 100ms frame hitch to a 33.33ms step',
    () {
      final vsync = _ManualTickerProvider();
      var value = 0.0;
      final controller = LerpController(
        initialValue: 0.0,
        getter: () => value,
        setter: (v) => value = v,
        vsync: vsync,
      );
      addTearDown(controller.dispose);
      controller.lerp(1000.0);
      // Establish _lastElapsed with the initial frame.
      vsync.tick(Duration.zero);
      final afterInitial = value;
      final remaining = 1000.0 - afterInitial;

      // Simulate a 100ms single-frame hitch.
      vsync.tick(const Duration(milliseconds: 100));
      final hitchStep = value - afterInitial;
      final maxExpectedAlpha = 1.0 - math.exp(-(1.0 / 30.0) / 0.060);
      expect(hitchStep / remaining, closeTo(maxExpectedAlpha, 0.001));
    },
  );

  test(
    'LerpController free-spin wheel burst produces smooth bounded steps',
    () {
      final vsync = _ManualTickerProvider();
      var value = 0.0;
      final controller = LerpController(
        initialValue: 0.0,
        getter: () => value,
        setter: (v) => value = v,
        vsync: vsync,
      );
      addTearDown(controller.dispose);
      final steps = <double>[];
      var target = 0.0;
      for (var i = 1; i <= 15; i++) {
        target += 60.0;
        controller.lerp(target);
        final prev = value;
        vsync.tick(Duration(milliseconds: i * 16));
        steps.add(value - prev);
      }
      expect(steps, everyElement(greaterThan(0.0)));
      // Steady one-way burst steps stay bounded well below a full multi-notch jump.
      expect(steps, everyElement(lessThan(80.0)));
    },
  );

  testWidgets(
    'AxReveal RepaintBoundary isolates child CustomPaint during hover and scroll updates',
    (tester) async {
      var paintCount = 0;
      await tester.pumpWidget(
        FluentApp(
          home: RevealEffectContext(
            child: Align(
              alignment: Alignment.topLeft,
              child: SizedBox(
                width: 200,
                height: 200,
                child: AxReveal(
                  child: CustomPaint(
                    painter: _CountingPainter(() => paintCount++),
                    child: const SizedBox.expand(),
                  ),
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(paintCount, 1);

      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: const Offset(20, 20));
      await mouse.moveTo(const Offset(40, 40));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));

      for (var i = 0; i < 6; i++) {
        final pos = Offset(40.0 + i * 15, 40.0 + i * 10);
        await tester.sendEventToBinding(
          PointerScrollEvent(position: pos, scrollDelta: const Offset(0, 40)),
        );
        await mouse.moveTo(pos);
        await tester.pump(const Duration(milliseconds: 16));
      }
      await tester.pumpAndSettle();
      expect(paintCount, 1);
      await tester.pumpWidget(const SizedBox());
    },
  );
}

class _ManualTickerProvider implements TickerProvider {
  Ticker? _ticker;
  TickerCallback? _onTick;

  @override
  Ticker createTicker(TickerCallback onTick) {
    _onTick = onTick;
    _ticker = Ticker(onTick);
    return _ticker!;
  }

  void tick(Duration elapsed) {
    if (_ticker?.isActive ?? false) _onTick?.call(elapsed);
  }
}

class _CountingPainter extends CustomPainter {
  final VoidCallback onPaint;
  _CountingPainter(this.onPaint);

  @override
  void paint(Canvas canvas, Size size) {
    onPaint();
    canvas.drawRect(Offset.zero & size, Paint()..color = Colors.black);
  }

  @override
  bool shouldRepaint(covariant _CountingPainter oldDelegate) => false;
}
