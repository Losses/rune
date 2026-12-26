import 'dart:typed_data';
import 'dart:ui' as ui;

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
import 'package:rune/widgets/tile/cover_art.dart';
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

    test('computeFFTVisibleBounds allows top glow bleed and clips bottom half and horizontal overflow', () {
      const reach = 3 * SpectrumGlow.blurSigma; // 36.0

      // Normal mode (non-lab, topCenter) on a wide viewport: top bleed unclipped,
      // bottom half still clipped.
      final desktopTop = computeFFTVisibleBounds(
        parentWidth: 1400,
        parentHeight: 80,
        viewportWidth: 1440,
        alignment: Alignment.topCenter,
      );
      expect(desktopTop, const Rect.fromLTRB(0, -reach, 1400, 80));

      // Lab mode (bottomCenter) on a wide viewport: bottom half only.
      final desktopBottom = computeFFTVisibleBounds(
        parentWidth: 1400,
        parentHeight: 80,
        viewportWidth: 1440,
        alignment: Alignment.bottomCenter,
      );
      expect(desktopBottom, const Rect.fromLTRB(0, 80, 1400, 160));

      // Mid-transition lerp (center): middle band.
      final mid = computeFFTVisibleBounds(
        parentWidth: 1200,
        parentHeight: 80,
        viewportWidth: 1200,
        alignment: Alignment.center,
      );
      expect(mid, const Rect.fromLTRB(0, 40, 1200, 120));

      // Narrow portrait viewport with centered 1200px spectrum container.
      final phoneTop = computeFFTVisibleBounds(
        parentWidth: 1200,
        parentHeight: 80,
        viewportWidth: 400,
        alignment: Alignment.topCenter,
      );
      expect(phoneTop, const Rect.fromLTRB(400, -reach, 800, 80));
    });

    test('SpectrumGlow clips to visibleBounds, uses 3*sigma reach, and skips offscreen uniforms', () async {
      final program = await ui.FragmentProgram.fromAsset(
        'lib/shaders/spectrum_glow.frag',
      );
      final uploadedIndices = <int>{};
      final glow = SpectrumGlow(
        program.fragmentShader(),
        debugOnSetFloat: (index, _) => uploadedIndices.add(index),
      );
      addTearDown(glow.dispose);
      uploadedIndices.clear();

      // 512 bars across 1200px -> barWidth = 2.34375px.
      // Single bar at center (index 256) checks exact 3*sigma = 36px reach.
      final values = Float32List(512);
      values[0] = 0.8; // Far left offscreen
      values[256] = 0.5; // Center visible
      values[511] = 0.8; // Far right offscreen

      final recorder = ui.PictureRecorder();
      final canvas = Canvas(recorder);
      const size = Size(1200, 160);
      final visible = computeFFTVisibleBounds(
        parentWidth: 1200,
        parentHeight: 80,
        viewportWidth: 400,
        alignment: Alignment.topCenter,
      );
      glow.paint(
        canvas,
        size,
        values,
        const Color(0xFFFFFFFF),
        visibleBounds: visible,
      );
      recorder.endRecording().dispose();

      final rect = glow.lastActiveRect;
      expect(rect, isNotNull);
      const barWidth = 1200.0 / 512.0;
      const reach = 3 * SpectrumGlow.blurSigma; // 36.0
      expect(rect!.left, closeTo((256 - 0.5) * barWidth - reach, 1e-4));
      expect(rect.right, closeTo((256 + 0.5) * barWidth + reach, 1e-4));
      // Clipped vertically to non-lab upper half [0, 80].
      expect(rect.top, closeTo(80.0 - (0.5 * 80.0 + reach), 1e-4));
      expect(rect.bottom, closeTo(80.0, 1e-4));

      // Offscreen edge bars must NOT trigger uniform uploads.
      expect(uploadedIndices.contains(0), isFalse);
      expect(uploadedIndices.contains(511), isFalse);
      expect(uploadedIndices.contains(256), isTrue);

      // Verify left/right 36px glow safety margin bars DO upload uniforms.
      // visible.left = 400, so bar near (400 - 36) / barWidth ~ 155 is in margin.
      uploadedIndices.clear();
      final marginValues = Float32List(512);
      const marginBar = 156;
      marginValues[marginBar] = 0.5;
      final rec2 = ui.PictureRecorder();
      glow.paint(
        Canvas(rec2),
        size,
        marginValues,
        const Color(0xFFFFFFFF),
        visibleBounds: visible,
      );
      rec2.endRecording().dispose();
      expect(uploadedIndices.contains(marginBar), isTrue);
      expect(glow.lastActiveRect, isNotNull);
      expect(glow.lastActiveRect!.left, closeTo(400.0, 1e-4));

      // Max-amplitude bar preserves the full 3*sigma upward bleed (-36.0)
      // while keeping the bottom half clipped at 80.0.
      final maxValues = Float32List(512);
      maxValues[256] = 1.0;
      final rec3 = ui.PictureRecorder();
      glow.paint(
        Canvas(rec3),
        size,
        maxValues,
        const Color(0xFFFFFFFF),
        visibleBounds: visible,
      );
      rec3.endRecording().dispose();
      expect(glow.lastActiveRect, isNotNull);
      expect(glow.lastActiveRect!.top, closeTo(-reach, 1e-4));
      expect(glow.lastActiveRect!.bottom, closeTo(80.0, 1e-4));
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

  group('CoverArt filterQuality selection', () {
    test('selectCoverArtFilterQuality skips mipmaps when not downscaled', () {
      // size = 64, dpr = 2.625 -> physicalSize = 168, cachedSize = 128 <= 168.
      expect(
        selectCoverArtFilterQuality(cachedSize: 128, physicalSize: 168),
        FilterQuality.low,
      );
      // 1:1 exact match.
      expect(
        selectCoverArtFilterQuality(cachedSize: 128, physicalSize: 128),
        FilterQuality.low,
      );
      // size = 64, dpr = 3.0 -> physicalSize = 192, cachedSize = 256 > 192.
      expect(
        selectCoverArtFilterQuality(cachedSize: 256, physicalSize: 192),
        FilterQuality.medium,
      );
      // Unbounded fallback (size == null).
      expect(
        selectCoverArtFilterQuality(cachedSize: 1024, physicalSize: null),
        FilterQuality.medium,
      );
    });

    testWidgets('uses FilterQuality.low for magnification and medium for minification',
        (tester) async {
      await tester.pumpWidget(
        const FluentApp(
          home: MediaQuery(
            data: MediaQueryData(devicePixelRatio: 2.625),
            child: CoverArt(path: '/tmp/nonexistent_cover.png', size: 64),
          ),
        ),
      );
      final magnifiedImage = tester.widget<Image>(find.byType(Image));
      expect(magnifiedImage.filterQuality, FilterQuality.low);

      await tester.pumpWidget(
        const FluentApp(
          home: MediaQuery(
            data: MediaQueryData(devicePixelRatio: 3.0),
            child: CoverArt(path: '/tmp/nonexistent_cover.png', size: 64),
          ),
        ),
      );
      final minifiedImage = tester.widget<Image>(find.byType(Image));
      expect(minifiedImage.filterQuality, FilterQuality.medium);
    });
  });
}
