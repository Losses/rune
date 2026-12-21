import 'dart:async';

import 'package:flutter/scheduler.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

/// A 60 Hz refresh.
const _refresh60 = Duration(microseconds: 16667);

/// Runs a ticker that draws at [fps] on a [TierFramePace] and sleeps between
/// the frames it draws, over [refreshes] refreshes of a [refreshRate] screen.
/// Returns the refreshes it drew on and the refreshes something asked a
/// frame for.
///
/// A refresh runs a frame if a frame was asked for before it began. The
/// frame's time is the refresh's time plus [ahead] (on the Radxa ZERO 3
/// about the next refresh); its callbacks begin [late] after the refresh (a
/// UI thread busy with something else). [skew] moves the pace's clock on a
/// refresh. The ticker's timers fire [timerLate] late.
Future<(List<int>, List<int>)> _run(
  WidgetTester tester, {
  required int fps,
  required int refreshes,
  double refreshRate = 60,
  Duration ahead = Duration.zero,
  Duration Function(int refresh)? late,
  Duration Function(int refresh)? skew,
  Duration timerLate = Duration.zero,
}) async {
  final refreshTime = Duration(microseconds: (1e6 / refreshRate).round());
  final binding = tester.binding;
  Duration now() =>
      Duration(microseconds: binding.clock.now().microsecondsSinceEpoch);

  var refresh = 0;
  final pace = TierFramePace(
    clock: () => now() + (skew?.call(refresh) ?? Duration.zero),
  );
  final sleep = TierTickerSleep(
    timer: (wait, wake) => Timer(wait + timerLate, wake),
  );
  final drew = <int>[];
  late final Ticker ticker;
  // As the visualizer and the spectrum do: ask the pace, draw or not, then
  // sleep.
  ticker = Ticker((_) {
    if (pace.due(SchedulerBinding.instance.currentFrameTimeStamp, fps)) {
      drew.add(refresh);
    }
    sleep.untilDue(ticker, pace, fps, refreshRate);
  });

  final asked = <int>[];
  final start = now();
  ticker.start();
  for (refresh = 0; refresh < refreshes; refresh++) {
    final at = start + refreshTime * refresh;
    // Time passes up to the refresh and the timers due before it fire.
    await binding.delayed(at - now());
    if (!binding.hasScheduledFrame) continue;
    asked.add(refresh);
    final wait = late?.call(refresh) ?? Duration.zero;
    if (wait > Duration.zero) await binding.delayed(wait);
    binding.handleBeginFrame(at + ahead);
    binding.handleDrawFrame();
  }
  sleep.cancel();
  ticker.dispose();
  return (drew, asked);
}

void main() {
  // A ticker asks for every frame. Between the frames a paced tier draws
  // (e.g. every third refresh at 20 fps, or every second refresh at 30 fps on
  // T0/T1) those frames drew nothing new but still went through the raster
  // thread and the GPU: on a Radxa ZERO 3 a 20 fps scene then drew at 17 to
  // 19 fps.
  testWidgets('at 20 fps a sleeping ticker asks only for the frames it draws', (
    tester,
  ) async {
    final (drew, asked) = await _run(tester, fps: 20, refreshes: 13);
    expect(drew, [0, 3, 6, 9, 12]);
    expect(asked, drew);
  });

  testWidgets('on T1 a sleeping ticker asks only for the frames it draws', (
    tester,
  ) async {
    final (drew, asked) = await _run(tester, fps: 30, refreshes: 9);
    expect(drew, [0, 2, 4, 6, 8]);
    expect(asked, drew);
  });

  // On the Radxa ZERO 3 (flutter-pi) a frame's callbacks begin about a
  // refresh before the frame's time.
  testWidgets('frames timed by the refresh that shows them', (tester) async {
    final (drew, asked) = await _run(
      tester,
      fps: 20,
      refreshes: 13,
      ahead: _refresh60,
    );
    expect(drew, [0, 3, 6, 9, 12]);
    expect(asked, drew);
  });

  // A ticker that slept a fixed time from its callback would, after a frame
  // that began 12 ms late, wake after the next frame that draws had begun
  // and draw a refresh late.
  testWidgets('a frame that began late still wakes in time for the next', (
    tester,
  ) async {
    final (drew, asked) = await _run(
      tester,
      fps: 20,
      refreshes: 16,
      late: (refresh) => refresh == 3 || refresh == 9
          ? const Duration(milliseconds: 12)
          : Duration.zero,
    );
    expect(drew, [0, 3, 6, 9, 12, 15]);
    expect(asked, drew);
  });

  // Dart's timers on Windows fire up to 16 ms late (median 7 ms, measured on
  // a Windows laptop); a ticker that woke for the refresh that draws, 10 ms
  // before it at 20 fps and 8 ms before it at 30, would miss it.
  testWidgets('timers that fire 16 ms late still wake in time', (tester) async {
    for (final (fps, every) in [(20, 3), (30, 2)]) {
      final (drew, asked) = await _run(
        tester,
        fps: fps,
        refreshes: 13,
        timerLate: const Duration(milliseconds: 16),
      );
      expect(drew, [for (var i = 0; i < 13; i += every) i]);
      expect(asked, drew);
    }
  });

  testWidgets('on a 120 Hz screen a sleeping ticker asks only for the frames '
      'it draws', (tester) async {
    final (drew, asked) = await _run(
      tester,
      fps: 20,
      refreshes: 25,
      refreshRate: 120,
    );
    expect(drew, [0, 6, 12, 18, 24]);
    expect(asked, drew);
  });

  // Should one frame seem to begin 20 ms early (a clock read out of turn),
  // the ticker wakes early and asks for frames that draw nothing, but only
  // until the measure of when frames begin has risen back.
  testWidgets('a frame that seemed to begin early stops counting', (
    tester,
  ) async {
    final (drew, asked) = await _run(
      tester,
      fps: 20,
      refreshes: 600,
      skew: (refresh) =>
          refresh == 3 ? const Duration(milliseconds: -20) : Duration.zero,
    );
    expect(drew, [for (var i = 0; i < 600; i += 3) i]);
    expect(asked.length, lessThan(drew.length + 200));
    expect(asked.where((r) => r >= 480), drew.where((r) => r >= 480));
  });
}
