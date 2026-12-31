import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import '../../widgets/start_screen/providers/start_screen_layout_manager.dart';

/// Pumps [count] frames of 16 ms. The wave moves by one step in each frame, so a
/// single long pump moves it only once.
Future<void> _pumpTicks(WidgetTester tester, int count) async {
  for (var i = 0; i < count; i += 1) {
    await tester.pump(const Duration(milliseconds: 16));
  }
}

void main() {
  group('StartScreenLayoutManager', () {
    testWidgets(
      'playAnimations with no registered items does not mark animations finished',
      (tester) async {
        final manager = StartScreenLayoutManager();
        addTearDown(manager.dispose);

        // Premature call before any tiles mount must be a no-op.
        manager.playAnimations(1.0);
        await _pumpTicks(tester, 4);

        var started = 0;
        final result = manager.registerItem(0, 0, 0, () => started++);
        expect(result.skipAnimation, isFalse);
        expect(result.data, isNotNull);

        manager.playAnimations(1.0);
        await _pumpTicks(tester, 2);
        expect(started, 1);
      },
    );

    testWidgets(
      'item registered behind active wave skips animation without double-triggering',
      (tester) async {
        final manager = StartScreenLayoutManager();
        addTearDown(manager.dispose);

        var farStarted = 0;
        manager.registerItem(0, 0, 10, () => farStarted++);

        // Advance wave 3 ticks (distance = 3.0), well below 10.0.
        manager.playAnimations(1.0);
        await _pumpTicks(tester, 3);
        expect(farStarted, 0);

        // Register an item at distance 0.0 behind the active wave.
        var lateStarted = 0;
        final result = manager.registerItem(0, 0, 0, () => lateStarted++);
        expect(result.skipAnimation, isTrue);

        // Advance past the far item's distance so the wave finishes.
        await _pumpTicks(tester, 12);
        expect(farStarted, 1);
        expect(lateStarted, 0);
      },
    );

    testWidgets(
      'item registered ahead of initial maxDistance animates at its own distance',
      (tester) async {
        final manager = StartScreenLayoutManager();
        addTearDown(manager.dispose);

        var nearStarted = 0;
        manager.registerItem(0, 0, 1, () => nearStarted++);

        // Start wave with initial maxDistance = 1.0 (speed 0.5 per 16ms tick).
        manager.playAnimations(0.5);

        // Register a farther item at distance 5.0 while the wave is running.
        var farStarted = 0;
        final result = manager.registerItem(0, 0, 5, () => farStarted++);
        expect(result.skipAnimation, isFalse);

        // After 3 ticks (distance = 1.5), near item has started,
        // but far item at distance 5.0 must NOT have snapped in at stale maxDistance 1.0.
        await _pumpTicks(tester, 3);
        expect(nearStarted, 1);
        expect(farStarted, 0);

        // After 8 more ticks (total distance = 5.5 > 5.0), far item starts.
        await _pumpTicks(tester, 8);
        expect(farStarted, 1);
      },
    );

    testWidgets(
      'deferred playAnimations starts once items register and is cleared by reset',
      (tester) async {
        final manager = StartScreenLayoutManager();
        addTearDown(manager.dispose);

        // Request playback before any items mount.
        manager.playAnimations(1.0);
        await _pumpTicks(tester, 4);

        // First registered item starts the deferred wave without a second call.
        var started = 0;
        final result = manager.registerItem(0, 0, 0, () => started++);
        expect(result.skipAnimation, isFalse);
        await _pumpTicks(tester, 2);
        expect(started, 1);

        // Resetting before items mount clears any pending play request.
        manager.cleanup();
        manager.resetAnimations();
        manager.playAnimations(1.0);
        manager.resetAnimations();

        var afterResetStarted = 0;
        manager.registerItem(0, 0, 0, () => afterResetStarted++);
        await _pumpTicks(tester, 4);
        expect(afterResetStarted, 0);
      },
    );

    testWidgets(
      'stale overlapping replayAfter does not reset or replay a newer wave',
      (tester) async {
        final manager = StartScreenLayoutManager();
        addTearDown(manager.dispose);

        var started = 0;
        manager.registerItem(0, 0, 0, () => started++);

        final firstReload = Completer<void>();
        final secondReload = Completer<void>();

        final firstReplay = manager.replayAfter(firstReload.future);
        final secondReplay = manager.replayAfter(secondReload.future);

        // Newer reload completes first and plays the wave once.
        secondReload.complete();
        await secondReplay;
        await tester.pump(const Duration(milliseconds: 60));
        await _pumpTicks(tester, 4);
        expect(started, 1);

        // Stale earlier reload completes later and must NOT reset or replay.
        firstReload.complete();
        await firstReplay;
        await tester.pump(const Duration(milliseconds: 60));
        await _pumpTicks(tester, 4);
        expect(started, 1);
      },
    );

    testWidgets(
      'resetAnimations invokes registered item resetAnimation callbacks',
      (tester) async {
        final manager = StartScreenLayoutManager();
        addTearDown(manager.dispose);

        var started = 0;
        var resets = 0;
        manager.registerItem(
          0,
          0,
          0,
          () => started++,
          null,
          1,
          1,
          () => resets++,
        );

        manager.playAnimations(1.0);
        await _pumpTicks(tester, 4);
        expect(started, 1);
        expect(resets, 0);

        manager.resetAnimations();
        expect(resets, 1);

        manager.playAnimations(1.0);
        await _pumpTicks(tester, 4);
        expect(started, 2);
        expect(resets, 1);
      },
    );

    testWidgets(
      'per-frame trigger cap wakes items monotonically and waits until all finish',
      (tester) async {
        final manager = StartScreenLayoutManager(maxTriggersPerFrame: 4);
        addTearDown(manager.dispose);

        final triggeredOrder = <int>[];
        for (var i = 0; i < 12; i++) {
          final index = i;
          manager.registerItem(
            0,
            0,
            index,
            () => triggeredOrder.add(index),
          );
        }

        // First frame with high speed sweeps past all distances (max = 11.0).
        // Per-frame cap must wake only the 4 closest items on frame 1.
        manager.playAnimations(20.0);
        await tester.pump(const Duration(milliseconds: 16));
        expect(triggeredOrder, [0, 1, 2, 3]);

        // Frame 2 wakes the next 4 closest items.
        await tester.pump(const Duration(milliseconds: 16));
        expect(triggeredOrder, [0, 1, 2, 3, 4, 5, 6, 7]);

        // Frame 3 wakes the final 4 items and finishes the wave.
        await tester.pump(const Duration(milliseconds: 16));
        expect(triggeredOrder, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);

        // Wave is now finished; registering another item skips animation.
        final lateResult = manager.registerItem(0, 0, 20, () {});
        expect(lateResult.skipAnimation, isTrue);
      },
    );
  });
}
