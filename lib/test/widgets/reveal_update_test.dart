import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/ax_reveal/ax_reveal.dart';
import 'package:rune/widgets/ax_reveal/utils/reveal_config.dart';
import 'package:rune/widgets/ax_reveal/utils/reveal_effect_controller.dart';
import 'package:rune/widgets/ax_reveal/widgets/reveal_effect_context.dart';
import 'package:rune/widgets/smooth_horizontal_scroll.dart';

class _Probe extends StatefulWidget {
  const _Probe({super.key});
  @override
  State<_Probe> createState() => _ProbeState();
}

class _ProbeState extends State<_Probe> {
  RevealEffectController? controller;
  int notifications = 0;
  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    controller ??= RevealEffectController(context, const RevealConfig())
      ..addListener(() => notifications++);
  }

  @override
  Widget build(BuildContext context) => SizedBox(
    key: controller!.widgetKey,
    width: 100,
    height: 100,
    child: const ColoredBox(color: Colors.transparent),
  );
  @override
  void dispose() {
    controller!.dispose();
    super.dispose();
  }
}

void main() {
  testWidgets('hover and press updates leave unaffected reveal controls idle', (
    tester,
  ) async {
    final near = GlobalKey<_ProbeState>();
    final far = GlobalKey<_ProbeState>();
    await tester.pumpWidget(
      FluentApp(
        home: RevealEffectContext(
          child: Stack(
            children: [
              Positioned(left: 0, top: 0, child: _Probe(key: near)),
              Positioned(left: 600, top: 0, child: _Probe(key: far)),
            ],
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: const Offset(50, 50));
    await tester.pumpAndSettle();
    near.currentState!.notifications = 0;
    far.currentState!.notifications = 0;
    await mouse.moveTo(const Offset(60, 50));
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();
    expect(near.currentState!.controller!.localPosition, const Offset(60, 50));
    expect(near.currentState!.notifications, 1);
    expect(far.currentState!.notifications, 0);
    expect(tester.binding.transientCallbackCount, 0);

    near.currentState!.notifications = 0;
    tester
        .state<RevealEffectContextState>(find.byType(RevealEffectContext))
        .forceRefresh();
    await tester.pumpAndSettle();
    expect(near.currentState!.notifications, 0);
    expect(far.currentState!.notifications, 0);

    near.currentState!.controller!.mouseDown();
    for (var i = 0; i < 5; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    expect(near.currentState!.notifications, greaterThan(0));
    expect(far.currentState!.notifications, 0);
    near.currentState!.controller!.mouseUp();
    await tester.pumpAndSettle();
    expect(near.currentState!.controller!.mouseDownAnimateLogicFrame, 0);
    expect(tester.binding.transientCallbackCount, 0);

    near.currentState!.notifications = 0;
    await mouse.removePointer();
    await tester.pumpAndSettle();
    expect(near.currentState!.controller!.localPosition, isNull);
    expect(near.currentState!.notifications, 1);
    expect(far.currentState!.notifications, 0);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('touch drag past kTouchSlop cancels press reveal while tap plays', (
    tester,
  ) async {
    await tester.pumpWidget(
      const FluentApp(
        home: RevealEffectContext(
          child: Align(
            alignment: Alignment.topLeft,
            child: SizedBox(
              width: 120,
              height: 120,
              child: AxReveal(
                child: ColoredBox(color: Colors.transparent),
              ),
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final state = tester.state<RevealEffectContextState>(
      find.byType(RevealEffectContext),
    );
    final controller = tester
        .widgetList<ListenableBuilder>(
          find.descendant(
            of: find.byType(AxReveal),
            matching: find.byType(ListenableBuilder),
          ),
        )
        .map((widget) => widget.listenable)
        .whereType<RevealEffectController>()
        .single;

    // 1. Touch drag exceeding kTouchSlop cancels the press reveal immediately.
    final drag = await tester.startGesture(
      const Offset(50, 50),
      kind: PointerDeviceKind.touch,
    );
    await tester.pump(const Duration(milliseconds: 16));
    expect(state.hasActiveAnimations, isTrue);

    await drag.moveBy(const Offset(0, kTouchSlop + 4));
    await tester.pump();
    expect(state.hasActiveAnimations, isFalse);
    expect(controller.mouseDownAnimateLogicFrame, 0);
    expect(tester.binding.transientCallbackCount, 0);

    await drag.up();
    await tester.pump();
    expect(state.hasActiveAnimations, isFalse);
    expect(controller.mouseDownAnimateLogicFrame, 0);

    // 2. Pointer cancel event cancels the press reveal immediately.
    final cancelled = await tester.startGesture(
      const Offset(50, 50),
      kind: PointerDeviceKind.touch,
    );
    await tester.pump(const Duration(milliseconds: 16));
    expect(state.hasActiveAnimations, isTrue);

    await cancelled.cancel();
    await tester.pump();
    expect(state.hasActiveAnimations, isFalse);
    expect(controller.mouseDownAnimateLogicFrame, 0);
    expect(tester.binding.transientCallbackCount, 0);

    // 3. Real touch tap within kTouchSlop plays the press reveal animation.
    final tap = await tester.startGesture(
      const Offset(50, 50),
      kind: PointerDeviceKind.touch,
    );
    await tester.pump(const Duration(milliseconds: 16));
    await tester.pump(const Duration(milliseconds: 16));
    expect(state.hasActiveAnimations, isTrue);
    expect(controller.mouseDownAnimateLogicFrame, greaterThan(0));

    await tap.up();
    await tester.pumpAndSettle();
    expect(state.hasActiveAnimations, isFalse);
    expect(controller.mouseDownAnimateLogicFrame, 0);

    await tester.pumpWidget(const SizedBox());
  });

  testWidgets(
    'scrolling a dense horizontal AxReveal0 strip updates entering tiles and clears exiting tiles',
    (tester) async {
      late ScrollController scrollController;
      final tileKeys = List.generate(120, (i) => ValueKey('tile_$i'));

      await tester.pumpWidget(
        FluentApp(
          home: Align(
            alignment: Alignment.topLeft,
            child: SizedBox(
              width: 800,
              height: 160,
              child: RevealEffectContext(
                child: SmoothHorizontalScroll(
                  builder: (_, scroll) {
                    scrollController = scroll;
                    return SingleChildScrollView(
                      controller: scroll,
                      scrollDirection: Axis.horizontal,
                      child: Row(
                        children: [
                          for (var i = 0; i < 120; i++)
                            SizedBox(
                              width: 120,
                              height: 120,
                              child: AxReveal0(
                                key: tileKeys[i],
                                child: const ColoredBox(color: Colors.black),
                              ),
                            ),
                        ],
                      ),
                    );
                  },
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      RevealEffectController controllerFor(int index) {
        final builder = tester.widget<ListenableBuilder>(
          find
              .descendant(
                of: find.byKey(tileKeys[index]),
                matching: find.byType(ListenableBuilder),
              )
              .first,
        );
        return builder.listenable as RevealEffectController;
      }

      // Hover over tile 0 with a stationary pointer.
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: const Offset(60, 60));
      await mouse.moveTo(const Offset(60, 60));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));

      expect(controllerFor(0).localPosition, isNotNull);
      expect(controllerFor(10).localPosition, isNull);

      // Scroll far enough so tile 0 leaves the hover radius and tile 10 enters.
      scrollController.jumpTo(1200);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));

      expect(controllerFor(0).localPosition, isNull);
      expect(controllerFor(10).localPosition, isNotNull);

      // Scroll back so tile 0 re-enters and tile 10 clears.
      scrollController.jumpTo(0);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));

      expect(controllerFor(0).localPosition, isNotNull);
      expect(controllerFor(10).localPosition, isNull);

      await tester.pumpWidget(const SizedBox());
    },
  );

  testWidgets(
    're-pressing restarts ripple from 0 and reset clears mousePressed',
    (tester) async {
      final probeKey = GlobalKey<_ProbeState>();
      await tester.pumpWidget(
        FluentApp(
          home: RevealEffectContext(
            child: _Probe(key: probeKey),
          ),
        ),
      );
      await tester.pumpAndSettle();

      final controller = probeKey.currentState!.controller!;
      final contextState = tester.state<RevealEffectContextState>(
        find.byType(RevealEffectContext),
      );

      // Press and advance 20 frames.
      controller.mouseDown();
      for (var i = 0; i < 20; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      final midFrame = controller.mouseDownAnimateLogicFrame;
      expect(midFrame, greaterThan(0.2));

      // Re-press while active: must cleanly restart from 0.
      controller.mouseDown();
      expect(controller.mouseDownAnimateLogicFrame, 0.0);
      expect(controller.animationUnit.mouseDownAnimateStartFrame, isNull);
      expect(controller.animationUnit.mouseDownAnimateReleasedFrame, isNull);
      expect(controller.animationUnit.cleanedUpForAnimation, isFalse);

      await tester.pump(const Duration(milliseconds: 16));
      expect(controller.mouseDownAnimateLogicFrame, lessThan(midFrame));

      // Hold past 60 frames: unit finishes and reset() clears mousePressed.
      for (var i = 0; i < 70; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      expect(controller.animationUnit.mousePressed, isFalse);
      expect(controller.mouseDownAnimateLogicFrame, 0.0);
      expect(contextState.hasActiveAnimations, isFalse);
      expect(tester.binding.transientCallbackCount, 0);

      // Removing the last active unit stops the ticker.
      controller.mouseDown();
      await tester.pump(const Duration(milliseconds: 16));
      expect(contextState.hasActiveAnimations, isTrue);
      contextState.removeUnit(controller.animationUnit);
      expect(contextState.hasActiveAnimations, isFalse);
      expect(tester.binding.transientCallbackCount, 0);

      await tester.pumpWidget(const SizedBox());
    },
  );
}
