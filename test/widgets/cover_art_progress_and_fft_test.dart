import 'dart:typed_data';

import 'package:flutter/material.dart' show SizedBox;
import 'package:flutter_test/flutter_test.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import 'package:rune/main.dart' show cafeMode;
import 'package:rune/providers/request_capabilities.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/providers/visualizer_lab.dart';
import 'package:rune/screens/cover_wall/widgets/cover_art_page_progress_bar.dart';
import 'package:rune/widgets/playback_controller/conrtoller_progress_bar.dart';
import 'package:rune/widgets/playback_controller/fft_visualize.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

void main() {
  group('FFTVisualize lossless hot-loop parity', () {
    test('SpectrumPace clamps delta frames with inline double branches', () {
      final pace = SpectrumPace(TierFramePace());

      // Normal 60 Hz frame step (~1.0 frame).
      final first = pace.tick(const Duration(milliseconds: 16), null, 60);
      expect(first, 1);
      expect(pace.lastDeltaFrames, closeTo(1.0, 0.05));

      // Huge stall should clamp to 6.0 frames.
      final stalled = pace.tick(const Duration(milliseconds: 500), null, 60);
      expect(stalled, 1);
      expect(pace.lastDeltaFrames, 6.0);

      // Non-positive elapsed time should use 60 / refreshRate fallback.
      final zero = pace.tick(const Duration(milliseconds: 500), null, 120);
      expect(zero, 1);
      expect(pace.lastDeltaFrames, closeTo(0.5, 1e-6));
    });

    test('smoothSpectrumBars matches reference exponential lerp for normal and mild', () {
      final current = Float32List.fromList([0.0, 0.25, 0.5, 0.75, 1.0]);
      final target = Float32List.fromList([1.0, 0.5, 0.5, 0.0, 0.25]);

      final changed = smoothSpectrumBars(current, target, 1.0);
      expect(changed, isTrue);
      expect(current[0], closeTo(0.2, 1e-6));
      expect(current[1], closeTo(0.3, 1e-6));
      expect(current[2], closeTo(0.5, 1e-6));
      expect(current[3], closeTo(0.6, 1e-6));
      expect(current[4], closeTo(0.85, 1e-6));

      final mildCur = Float32List.fromList([0.0, 0.5]);
      final mildTgt = Float32List.fromList([1.0, 0.5]);
      final mildChanged = smoothSpectrumBars(mildCur, mildTgt, 1.0, mild: true);
      expect(mildChanged, isTrue);
      expect(mildCur[0], closeTo(kMildSpectrumLerp, 1e-6));
      expect(mildCur[1], closeTo(0.5, 1e-6));

      // Multi-frame step matches spectrumStep.
      final multiCur = Float32List.fromList([0.0]);
      final multiTgt = Float32List.fromList([1.0]);
      smoothSpectrumBars(multiCur, multiTgt, 2.5);
      expect(multiCur[0], closeTo(spectrumStep(kSpectrumLerp, 2.5), 1e-6));
    });
  });

  group('CoverArtPageProgressBar repaint-only slider', () {
    testWidgets('uses ControllerProgressSlider and throttles semantics updates',
        (tester) async {
      cafeMode = false;
      final statusProvider = PlaybackStatusProvider();
      addTearDown(statusProvider.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<PlaybackStatusProvider>.value(
              value: statusProvider,
            ),
            ChangeNotifierProvider<RequestCapabilitiesProvider>(
              create: (_) => RequestCapabilitiesProvider(),
            ),
            ChangeNotifierProvider<VisualizerLabProvider>(
              create: (_) => VisualizerLabProvider(),
            ),
          ],
          child: const FluentApp(
            home: SizedBox(
              width: 360,
              height: 80,
              child: CoverArtPageProgressBar(shadows: []),
            ),
          ),
        ),
      );
      await tester.pump();

      expect(find.byType(ControllerProgressSlider), findsOneWidget);
      expect(find.byType(Slider), findsNothing);
      expect(find.byType(ProgressSliderSemantics), findsOneWidget);

      // Update progress within the same rounded integer percent: slider stays
      // mounted without needing fluent_ui Slider rebuilds.
      statusProvider.progressNotifier.value = (
        progressSeconds: 10.1,
        progressPercentage: 0.101,
      );
      await tester.pump();
      statusProvider.progressNotifier.value = (
        progressSeconds: 10.4,
        progressPercentage: 0.104,
      );
      await tester.pump();

      expect(find.byType(ControllerProgressSlider), findsOneWidget);
      expect(find.byType(Slider), findsNothing);
    });
  });
}
