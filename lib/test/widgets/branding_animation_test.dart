import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/banding_animation/branding_animation.dart';
import '../../widgets/banding_animation/branding_assets.dart';
import '../../widgets/banding_animation/branding_timeline_controller.dart';

class _ManualTickerProvider implements TickerProvider {
  @override
  Ticker createTicker(TickerCallback onTick) => Ticker(onTick);
}

void main() {
  setUpAll(() async {
    SettingsManager.useInMemoryForTesting();
    await SettingsManager().setValue<String>(kBandingSfxKey, 'mute');
  });

  group('BrandingTimelineController', () {
    test(
      'extrapolates audio clock, applies deadband, smooth slew, and hard snap',
      () {
        final events = <String>[];
        final controller = BrandingTimelineController(
          vsync: _ManualTickerProvider(),
          onMainMount: () => events.add('mount'),
          onMainReveal: () => events.add('reveal'),
          onCompleted: () => events.add('completed'),
        );
        addTearDown(controller.dispose);

        controller.start(withAudio: true, seqId: 10);
        expect(controller.isWaitingForAudioStart, isTrue);

        // Waiting for audio start keeps timeline at 0ms within startup timeout.
        controller.onTick(const Duration(milliseconds: 50));
        expect(controller.positionMs, 0.0);

        // Rust emits Started -> anchors at 0ms.
        controller.handleAudioClockEvent(
          seqId: 10,
          state: SfxClockState.started,
          positionMs: 0,
        );
        expect(controller.isWaitingForAudioStart, isFalse);
        expect(controller.positionMs, 0.0);

        // Local vsync extrapolation advances smoothly by 100ms.
        controller.onTick(const Duration(milliseconds: 150));
        expect(controller.positionMs, closeTo(100.0, 0.01));

        // Deadband (< 16ms error): rate stays 1.0.
        controller.handleAudioClockEvent(
          seqId: 10,
          state: SfxClockState.tick,
          positionMs: 110,
        );
        expect(controller.playbackRate, 1.0);
        expect(controller.positionMs, closeTo(100.0, 0.01));

        // Smooth slew (16ms <= |err| <= 80ms): rate slews gently without snap.
        controller.handleAudioClockEvent(
          seqId: 10,
          state: SfxClockState.tick,
          positionMs: 140,
        );
        expect(controller.playbackRate, greaterThan(1.0));
        expect(
          controller.playbackRate,
          lessThanOrEqualTo(1.0 + BrandingTimelineController.maxSlewAdjustment),
        );
        expect(controller.positionMs, closeTo(100.0, 0.01));

        // Negative slew when audio is behind by 40ms.
        controller.handleAudioClockEvent(
          seqId: 10,
          state: SfxClockState.tick,
          positionMs: 60,
        );
        expect(controller.playbackRate, lessThan(1.0));
        expect(
          controller.playbackRate,
          greaterThanOrEqualTo(
            1.0 - BrandingTimelineController.maxSlewAdjustment,
          ),
        );

        // Hard snap (|err| > 80ms): immediately recovers from stall.
        controller.handleAudioClockEvent(
          seqId: 10,
          state: SfxClockState.tick,
          positionMs: 500,
        );
        expect(controller.positionMs, 500.0);
        expect(controller.playbackRate, 1.0);

        // Ignores events from mismatched seqId.
        controller.handleAudioClockEvent(
          seqId: 999,
          state: SfxClockState.tick,
          positionMs: 3900,
        );
        expect(controller.positionMs, 500.0);

        // Advance through mount (3200), reveal (3850), and completion (4000).
        controller.onTick(const Duration(milliseconds: 2900));
        expect(events, ['mount']);

        controller.onTick(const Duration(milliseconds: 3550));
        expect(events, ['mount', 'reveal']);

        controller.onTick(const Duration(milliseconds: 3800));
        expect(controller.isCompleted, isTrue);
        expect(controller.positionMs, 4000.0);
        expect(events, ['mount', 'reveal', 'completed']);
      },
    );

    test('falls back seamlessly on mute, error, and startup timeout', () {
      // 1. Mute mode starts immediately on local clock.
      final muteController = BrandingTimelineController(
        vsync: _ManualTickerProvider(),
      );
      addTearDown(muteController.dispose);
      muteController.start(withAudio: false);
      expect(muteController.isUsingLocalClock, isTrue);
      muteController.onTick(const Duration(milliseconds: 100));
      expect(muteController.positionMs, closeTo(100.0, 0.01));

      // 2. Error event immediately switches to local clock.
      final errController = BrandingTimelineController(
        vsync: _ManualTickerProvider(),
      );
      addTearDown(errController.dispose);
      errController.start(withAudio: true, seqId: 2);
      errController.handleAudioClockEvent(
        seqId: 2,
        state: SfxClockState.error,
        positionMs: 0,
      );
      expect(errController.isUsingLocalClock, isTrue);
      expect(errController.isWaitingForAudioStart, isFalse);

      // 3. Startup timeout (400ms) falls back and preserves overshoot.
      final timeoutController = BrandingTimelineController(
        vsync: _ManualTickerProvider(),
      );
      addTearDown(timeoutController.dispose);
      timeoutController.start(withAudio: true, seqId: 3);
      timeoutController.onTick(const Duration(milliseconds: 200));
      expect(timeoutController.isWaitingForAudioStart, isTrue);
      expect(timeoutController.positionMs, 0.0);
      timeoutController.onTick(const Duration(milliseconds: 450));
      expect(timeoutController.isWaitingForAudioStart, isFalse);
      expect(timeoutController.isUsingLocalClock, isTrue);
      expect(timeoutController.positionMs, closeTo(50.0, 0.01));
    });
  });

  group('computeBlurPyramidBlend', () {
    test('clamps boundaries and interpolates adjacent sigma levels', () {
      final zero = computeBlurPyramidBlend(0.0);
      expect(zero.lowerIndex, 0);
      expect(zero.upperIndex, 0);
      expect(zero.upperWeight, 0.0);

      final negative = computeBlurPyramidBlend(-5.0);
      expect(negative.lowerIndex, 0);
      expect(negative.upperIndex, 0);

      final mid01 = computeBlurPyramidBlend(3.0);
      expect(mid01.lowerIndex, 0);
      expect(mid01.upperIndex, 1);
      expect(mid01.upperWeight, closeTo(0.5, 1e-6));
      expect(mid01.lowerWeight, closeTo(0.5, 1e-6));

      final mid12 = computeBlurPyramidBlend(11.0);
      expect(mid12.lowerIndex, 1);
      expect(mid12.upperIndex, 2);
      expect(mid12.upperWeight, closeTo(0.5, 1e-6));

      final mid23 = computeBlurPyramidBlend(28.0);
      expect(mid23.lowerIndex, 2);
      expect(mid23.upperIndex, 3);
      expect(mid23.upperWeight, closeTo(0.5, 1e-6));

      final maxSigma = computeBlurPyramidBlend(40.0);
      expect(maxSigma.lowerIndex, 3);
      expect(maxSigma.upperIndex, 3);
      expect(maxSigma.upperWeight, 0.0);

      final overMax = computeBlurPyramidBlend(60.0);
      expect(overMax.lowerIndex, 3);
      expect(overMax.upperIndex, 3);
    });
  });

  group('BrandingAnimation widget lifecycle', () {
    testWidgets(
      'does not reset when dependencies change and disposes cleanly',
      (tester) async {
        var mountCalls = 0;
        var revealCalls = 0;
        var completeCalls = 0;

        Widget buildTree(AccentColor accent) => FluentApp(
          theme: FluentThemeData(accentColor: accent),
          home: BrandingAnimation(
            onMainMount: () => mountCalls++,
            onMainReveal: () => revealCalls++,
            onCompleted: () => completeCalls++,
          ),
        );

        await tester.pumpWidget(buildTree(Colors.blue));
        await tester.pump();
        // The startup-sound lookup awaits the settings init future created in
        // setUpAll's real-async zone; let that cross-zone hop resolve (mute
        // falls back to the local clock) so the timed pumps below advance the
        // timeline rather than waiting for audio.
        await tester.runAsync(() => Future<void>.delayed(Duration.zero));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 2000));

        // Trigger didChangeDependencies mid-animation with a theme update.
        await tester.pumpWidget(buildTree(Colors.red));
        await tester.pump(const Duration(milliseconds: 2100));

        // If didChangeDependencies had reset the timeline at 2000ms, 2100ms
        // would not be enough to finish a 4000ms animation.
        expect(mountCalls, 1);
        expect(revealCalls, 1);
        expect(completeCalls, 1);

        // Clean unmount.
        await tester.pumpWidget(const SizedBox());
        await tester.pump();
      },
    );
  });
}
