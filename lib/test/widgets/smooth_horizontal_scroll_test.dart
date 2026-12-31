import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../widgets/ax_pressure.dart';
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

  testWidgets(
    'rapid free-spin wheel burst keeps wall-clock travel consistent across 60Hz, 30Hz, and 15Hz',
    (tester) async {
      Future<double> measureTravel(Duration frameInterval) async {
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
                  itemCount: 60,
                  itemBuilder: (_, i) => const ColoredBox(color: Colors.black),
                );
              },
            ),
          ),
        );
        await tester.pumpAndSettle();

        const totalWheelDelta = 8000.0;
        const burstMs = 330;
        var elapsedMs = 0;
        var sentDelta = 0.0;
        while (elapsedMs < burstMs) {
          final targetSent =
              totalWheelDelta *
              ((elapsedMs + frameInterval.inMilliseconds) / burstMs).clamp(
                0.0,
                1.0,
              );
          final delta = targetSent - sentDelta;
          if (delta > 0) {
            await tester.sendEventToBinding(
              PointerScrollEvent(
                position: const Offset(70, 75),
                scrollDelta: Offset(0, delta),
              ),
            );
            sentDelta = targetSent;
          }
          await tester.pump(frameInterval);
          elapsedMs += frameInterval.inMilliseconds;
        }
        final offset = controller.offset;
        await tester.pumpWidget(const SizedBox());
        return offset;
      }

      final travel60 = await measureTravel(const Duration(milliseconds: 16));
      final travel30 = await measureTravel(const Duration(milliseconds: 33));
      final travel15 = await measureTravel(const Duration(milliseconds: 66));

      // Verify the measurement is taken mid-flight, before full decay.
      expect(travel60, inExclusiveRange(1500.0, 7500.0));
      expect((travel30 - travel60).abs(), lessThan(400));
      expect((travel15 - travel60).abs(), lessThan(700));
    },
  );

  testWidgets(
    'rapid wheel burst past initial lazy maxScrollExtent preserves excess delta and reverses mid-flight',
    (tester) async {
      late SmoothScrollController controller;
      await tester.pumpWidget(
        FluentApp(
          home: SmoothHorizontalScroll(
            builder: (_, scroll) {
              controller = scroll as SmoothScrollController;
              return ListView.builder(
                controller: scroll,
                scrollDirection: Axis.horizontal,
                itemCount: 10,
                itemBuilder: (_, i) => SizedBox(
                  key: ValueKey(i),
                  width: i < 6 ? 200 : 4000,
                ),
              );
            },
          ),
        ),
      );
      await tester.pumpAndSettle();

      final initialMax = controller.position.maxScrollExtent;
      const intendedDelta = 3000.0;
      expect(intendedDelta, greaterThan(initialMax));

      for (var i = 0; i < 20; i++) {
        await tester.sendEventToBinding(
          const PointerScrollEvent(
            position: Offset(70, 75),
            scrollDelta: Offset(0, 150),
          ),
        );
      }
      // Advance only a few frames so the glide is past initialMax yet still moving.
      for (var i = 0; i < 12; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      final midFlight = controller.offset;
      expect(midFlight, greaterThan(initialMax));
      expect(midFlight, lessThan(intendedDelta));

      // Reversing mid-flight should immediately cancel forward excess and move back.
      await _wheel(tester, const Offset(0, -120));
      expect(controller.offset, lessThan(midFlight));
      await tester.pumpAndSettle();
      expect(controller.offset, closeTo(midFlight - 120, 1.0));

      // Full uninterrupted burst past initialMax should settle at the intended delta.
      controller.jumpTo(0);
      await tester.pumpAndSettle();
      for (var i = 0; i < 20; i++) {
        await tester.sendEventToBinding(
          const PointerScrollEvent(
            position: Offset(70, 75),
            scrollDelta: Offset(0, 150),
          ),
        );
      }
      await tester.pumpAndSettle();
      expect(controller.offset, closeTo(intendedDelta, 1.0));
    },
  );

  testWidgets(
    'fixed-extent SingleChildScrollView clamps wheel target at maxScrollExtent',
    (tester) async {
      late SmoothScrollController controller;
      await tester.pumpWidget(
        FluentApp(
          home: SmoothHorizontalScroll(
            builder: (_, scroll) {
              controller = scroll as SmoothScrollController;
              return SingleChildScrollView(
                controller: scroll,
                scrollDirection: Axis.horizontal,
                child: const SizedBox(width: 1200, height: 200),
              );
            },
          ),
        ),
      );
      await tester.pumpAndSettle();

      final maxExtent = controller.position.maxScrollExtent;
      expect(maxExtent, greaterThan(0));
      for (var i = 0; i < 20; i++) {
        await _wheel(tester, const Offset(0, 150));
      }
      await tester.pumpAndSettle();
      expect(controller.offset, closeTo(maxExtent, .01));

      // Reversing after clamping must respond immediately without draining excess delta.
      await _wheel(tester, const Offset(0, -100));
      expect(controller.offset, lessThan(maxExtent));
      await tester.pumpAndSettle();
      expect(controller.offset, closeTo(maxExtent - 100, .01));
    },
  );

  testWidgets(
    'fixed-extent SingleChildScrollView keeps clamping wheel target after position replacement',
    (tester) async {
      final disableAnimations = ValueNotifier<bool>(true);
      addTearDown(disableAnimations.dispose);
      late SmoothScrollController controller;
      await tester.pumpWidget(
        ValueListenableBuilder<bool>(
          valueListenable: disableAnimations,
          builder: (_, reduced, __) => MediaQuery(
            data: MediaQueryData(disableAnimations: reduced),
            child: Directionality(
              textDirection: TextDirection.ltr,
              child: SmoothHorizontalScroll(
                builder: (_, scroll) {
                  controller = scroll as SmoothScrollController;
                  return SingleChildScrollView(
                    controller: scroll,
                    scrollDirection: Axis.horizontal,
                    child: const SizedBox(width: 1200, height: 200),
                  );
                },
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      final firstPosition = controller.position;
      // Toggle disableAnimations to trigger ScrollableState._updatePosition
      // (createScrollPosition followed by detach(oldPosition)).
      disableAnimations.value = false;
      await tester.pumpAndSettle();
      expect(controller.position, isNot(same(firstPosition)));

      final maxExtent = controller.position.maxScrollExtent;
      expect(maxExtent, greaterThan(0));
      for (var i = 0; i < 20; i++) {
        await _wheel(tester, const Offset(0, 150));
      }
      await tester.pumpAndSettle();
      expect(controller.offset, closeTo(maxExtent, .01));

      await _wheel(tester, const Offset(0, -100));
      expect(controller.offset, lessThan(maxExtent));
      await tester.pumpAndSettle();
      expect(controller.offset, closeTo(maxExtent - 100, .01));
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );
}
