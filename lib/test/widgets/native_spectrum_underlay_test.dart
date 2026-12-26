import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/playback_controller/native_spectrum_underlay.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('shouldUseNativeSpectrumUnderlay', () {
    test('returns true only on Android when mounted and unobstructed', () {
      expect(
        shouldUseNativeSpectrumUnderlay(
          isAndroid: true,
          fftMounted: true,
          mainContentBehindChrome: false,
          labMode: false,
          showDisk: false,
        ),
        isTrue,
      );
    });

    test('falls back on non-Android platforms', () {
      expect(
        shouldUseNativeSpectrumUnderlay(
          isAndroid: false,
          fftMounted: true,
          mainContentBehindChrome: false,
          labMode: false,
          showDisk: false,
        ),
        isFalse,
      );
    });

    test('falls back when mainContentBehindChrome is true', () {
      expect(
        shouldUseNativeSpectrumUnderlay(
          isAndroid: true,
          fftMounted: true,
          mainContentBehindChrome: true,
          labMode: false,
          showDisk: false,
        ),
        isFalse,
      );
    });

    test('falls back when labMode is true', () {
      expect(
        shouldUseNativeSpectrumUnderlay(
          isAndroid: true,
          fftMounted: true,
          mainContentBehindChrome: false,
          labMode: true,
          showDisk: false,
        ),
        isFalse,
      );
    });

    test('falls back when showDisk is true', () {
      expect(
        shouldUseNativeSpectrumUnderlay(
          isAndroid: true,
          fftMounted: true,
          mainContentBehindChrome: false,
          labMode: false,
          showDisk: true,
        ),
        isFalse,
      );
    });

    test('falls back when FFTVisualize is not mounted', () {
      expect(
        shouldUseNativeSpectrumUnderlay(
          isAndroid: true,
          fftMounted: false,
          mainContentBehindChrome: false,
          labMode: false,
          showDisk: false,
        ),
        isFalse,
      );
    });
  });

  group('NativeSpectrumUnderlayController', () {
    setUp(() {
      NativeSpectrumUnderlayController.instance.resetForTesting();
    });

    tearDown(() {
      NativeSpectrumUnderlayController.instance.resetForTesting();
    });

    test('gates active notifier on chrome flags and mount state', () {
      final controller = NativeSpectrumUnderlayController.instance;
      controller.debugIsAndroidOverride = true;

      expect(controller.active.value, isFalse);

      controller.setFftMounted(true);
      expect(controller.active.value, isTrue);

      controller.updateChromeState(
        mainContentBehindChrome: true,
        labMode: false,
        showDisk: false,
      );
      expect(controller.active.value, isFalse);

      controller.updateChromeState(
        mainContentBehindChrome: false,
        labMode: true,
        showDisk: false,
      );
      expect(controller.active.value, isFalse);

      controller.updateChromeState(
        mainContentBehindChrome: false,
        labMode: false,
        showDisk: true,
      );
      expect(controller.active.value, isFalse);

      controller.updateChromeState(
        mainContentBehindChrome: false,
        labMode: false,
        showDisk: false,
      );
      expect(controller.active.value, isTrue);

      controller.setFftMounted(false);
      expect(controller.active.value, isFalse);
    });
  });

  group('computeSpectrumTopBleedDp & computeNativeSpectrumUnderlayBounds', () {
    test('computes exact analytical 3*sigma bleed after Transform', () {
      // reach = 3 * 12 = 36, translateY = 10, scaleY = 0.9 -> 0.9 * (-26) = -23.4
      expect(computeSpectrumTopBleedDp(), closeTo(23.4, 1e-6));
    });

    test('expands SurfaceView upward by bleedDp and aligns bar origin', () {
      final bounds = computeNativeSpectrumUnderlayBounds(
        viewportWidth: 2340 / 2.625,
        viewportHeight: 1080 / 2.625,
        bottomPadding: 0,
        barHeightDp: 80,
        dpr: 2.625,
      );
      final barTopPx = ((1080 / 2.625 - 80) * 2.625).round(); // 870
      final expectedRawTop =
          ((1080 / 2.625 - 80 - 23.4) * 2.625).floor(); // floor(808.575) = 808
      expect(bounds.widthPx, 2340);
      expect(bounds.topPx, expectedRawTop);
      expect(bounds.heightPx, 1080 - expectedRawTop);
      // Actual bleed keeps barY = 0 anchored exactly at barTopPx.
      expect(bounds.bleedDp, closeTo((barTopPx - bounds.topPx) / 2.625, 1e-6));
      expect(bounds.topPx <= (1080 / 2.625 - 80 - 23.4) * 2.625, isTrue);
    });

    test('clamps topPx to zero on tiny viewports', () {
      final bounds = computeNativeSpectrumUnderlayBounds(
        viewportWidth: 320,
        viewportHeight: 90,
        bottomPadding: 0,
        barHeightDp: 80,
        dpr: 2.0,
      );
      expect(bounds.topPx, 0);
      expect(bounds.heightPx, 180);
      expect(bounds.bleedDp, closeTo(10.0, 1e-6));
    });
  });
}
