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
}
