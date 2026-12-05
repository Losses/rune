import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' show Size;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/providers/app_scale.dart';
import 'package:flutter/widgets.dart' show TextScaler;
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/utils/platform.dart';
import 'package:rune/widgets/app_viewport.dart';

void main() {
  test('loads only supported integer settings', () async {
    for (final value in [null, '125', 125.0, 101, double.nan]) {
      final scale = AppScaleProvider(
        read: () async => value,
        write: (_) async {},
      );
      await scale.initialize();
      expect(scale.percentage, 100);
      scale.dispose();
    }
    for (final value in AppScaleProvider.supportedPercentages) {
      final scale = AppScaleProvider(
        read: () async => value,
        write: (_) async {},
      );
      await scale.initialize();
      expect(scale.scaleFactor, value / 100);
      scale.dispose();
    }
  });

  test('writes in order and does not publish a failed write', () async {
    final writes = <int>[];
    final scale = AppScaleProvider(
      read: () async => null,
      write: (value) async {
        if (value == 150) throw StateError('failed');
        writes.add(value);
      },
    );
    final first = scale.setPercentage(125);
    final second = scale.setPercentage(200);
    await Future.wait([first, second]);
    expect(writes, [125, 200]);
    expect(scale.percentage, 200);
    await expectLater(scale.setPercentage(150), throwsStateError);
    expect(scale.percentage, 200);
    await scale.setPercentage(100);
    expect(scale.percentage, 100);
    scale.dispose();
  });
  test('late initialization cannot overwrite a newer choice', () async {
    final read = Completer<Object?>();
    final scale = AppScaleProvider(
      read: () => read.future,
      write: (_) async {},
    );
    final initialization = scale.initialize();
    await scale.setPercentage(150);
    read.complete(75);
    await initialization;
    expect(scale.percentage, 150);
    scale.dispose();
  });

  test('pending read and write may finish after disposal', () async {
    final read = Completer<Object?>();
    final write = Completer<void>();
    final scale = AppScaleProvider(
      read: () => read.future,
      write: (_) => write.future,
    );
    final initialization = scale.initialize();
    final operation = scale.setPercentage(125);
    await Future<void>.delayed(Duration.zero);
    scale.dispose();
    read.complete(75);
    write.complete();
    await Future.wait([initialization, operation]);
  });

  group('Automatic', () {
    // A screen's short side, in points, and the base it makes.
    const phones = <String, (double, double)>{
      'iPhone SE': (375, 1.103),
      'iPhone 17': (402, 1.182),
      'iPhone Air': (420, 1.235),
      'iPhone 17 Pro Max': (440, 1.294),
      'iPhone Duo folded': (466, 1.371),
    };
    const tablets = <String, (double, double)>{
      'iPhone Duo unfolded': (669, 1.15),
      'iPad mini': (744, 1.15),
      'iPad Air 11': (820, 1.206),
      'iPad Pro 11': (834, 1.226),
      'iPad 13': (1024, 1.35),
      'iPad Pro 13': (1032, 1.35),
    };

    test('the base of a phone makes its upright layout 340 pt wide', () {
      for (final MapEntry(key: name, value: (side, base)) in phones.entries) {
        expect(
          automaticBaseScale(Size(side, side * 2.1), isIPad: false),
          closeTo(base, 5e-4),
          reason: name,
        );
        expect(
          automaticBaseScale(Size(side * 2.1, side), isIPad: false),
          closeTo(base, 5e-4),
          reason: '$name on its side',
        );
      }
      expect(automaticBaseScale(const Size(320, 568), isIPad: false), 1.0);
      expect(automaticBaseScale(const Size(340, 700), isIPad: false), 1.0);
    });

    test('the base of a tablet follows its short side within 1.15..1.35', () {
      for (final MapEntry(key: name, value: (side, base)) in tablets.entries) {
        expect(
          automaticBaseScale(Size(side, side * 1.4), isIPad: false),
          closeTo(base, 5e-4),
          reason: name,
        );
        expect(
          automaticBaseScale(Size(side, side * 1.4), isIPad: true),
          closeTo(base, 5e-4),
          reason: '$name as an iPad',
        );
      }
      expect(automaticBaseScale(const Size(3000, 2500), isIPad: true), 1.35);
      expect(automaticBaseScale(const Size(400, 600), isIPad: true), 1.15);
    });

    test('a screen is a tablet\'s from 600 pt on its short side', () {
      expect(
        automaticBaseScale(const Size(599.9, 900), isIPad: false),
        closeTo(599.9 / 340, 1e-12),
      );
      expect(automaticBaseScale(const Size(600, 900), isIPad: false), 1.15);
      expect(automaticBaseScale(const Size(900, 600), isIPad: false), 1.15);
    });

    test('the base ignores a screen that is not there', () {
      expect(automaticBaseScale(Size.zero, isIPad: false), 1.0);
      expect(automaticBaseScale(Size.zero, isIPad: true), 1.0);
    });

    test('a phone upright is zune, and on its side keeps a phone layout', () {
      for (var side = 341.0; side < 600; side++) {
        final base = automaticBaseScale(Size(side, side * 2.17), isIPad: false);
        final portrait = Size(side, side * 2.17 - 60);
        final zoom = automaticZoom(base: base, textScale: 1, area: portrait);
        final width = portrait.width / zoom;
        expect(width, inExclusiveRange(330, 341), reason: '$side');
        expect(deviceTypesFor(portrait / zoom).active, DeviceType.zune);

        // The sides are kept clear of, the bottom is not on iOS.
        final landscape = Size(side * 2.17 - 120, side);
        final turned = automaticZoom(base: base, textScale: 1, area: landscape);
        expect(isPhoneLayoutSize(landscape / turned), isTrue, reason: '$side');
        expect(turned, greaterThanOrEqualTo(base - 0.02), reason: '$side');
        expect(turned, lessThanOrEqualTo(base));
      }
    });

    test('a tablet has the same base in every window and keeps a layout', () {
      const screen = Size(1032, 1376);
      final base = automaticBaseScale(screen, isIPad: true);
      for (var width = 320.0; width <= 1376; width += 8) {
        for (final height in [300.0, 600.0, 1032.0]) {
          final area = Size(width, height);
          final zoom = automaticZoom(base: base, textScale: 1, area: area);
          expect(zoom, lessThanOrEqualTo(base));
          if (zoom > 1) {
            expect(isPhoneLayoutSize(area / zoom), isTrue, reason: '$area');
          }
        }
      }
      // A narrow Split View column is zoomed, a short one is kept out of a
      // strip.
      expect(
        automaticZoom(base: base, textScale: 1, area: const Size(320, 1000)),
        base,
      );
      // A window too short for any layout of a phone keeps zoom 1 at most,
      // and one that fits is held out of a strip.
      expect(
        automaticZoom(base: base, textScale: 1, area: const Size(700, 100)),
        1.0,
      );
      const short = Size(700, 420);
      final held = automaticZoom(base: base, textScale: 1, area: short);
      expect(held, lessThan(base));
      expect(isPhoneLayoutSize(short / held), isTrue);
    });

    // Each area is a window less the insets kept clear of, before any zoom.
    const iPhone17 = Size(402, 874 - 62);
    const iPhone17OnItsSide = Size(874 - 2 * 62, 402);
    const iPhoneSE = Size(375, 667 - 20);
    const iPhoneSEOnItsSide = Size(667, 375);
    const iPadPro13 = Size(1032, 1376);
    const iPadPro13Narrow = Size(320, 1376);
    const devices = <String, (Size, Size)>{
      'iPhone 17': (iPhone17, Size(402, 874)),
      'iPhone 17 on its side': (iPhone17OnItsSide, Size(874, 402)),
      'iPhone SE': (iPhoneSE, Size(375, 667)),
      'iPhone SE on its side': (iPhoneSEOnItsSide, Size(667, 375)),
      'iPad Pro 13': (iPadPro13, Size(1032, 1376)),
      'iPad Pro 13 in Split View': (iPadPro13Narrow, Size(1032, 1376)),
    };
    const textScales = <double>[
      0.82,
      1.0,
      19 / 17,
      21 / 17,
      23 / 17,
      28 / 17,
      40 / 17,
      53 / 17,
    ];

    test('the text ends up as large as the design sets it', () {
      for (final MapEntry(key: name, value: (area, screen))
          in devices.entries) {
        final base = automaticBaseScale(
          screen,
          isIPad: name.startsWith('iPad'),
        );
        for (final t in textScales) {
          final zoom = automaticZoom(base: base, textScale: t, area: area);
          final scaler = AutomaticTextScaler(
            system: TextScaler.linear(t),
            base: base,
            zoom: zoom,
          );
          for (final font in [11.0, 17.0, 34.0]) {
            final system = t * font;
            final target = math.max(base * math.min(font, system), system);
            expect(
              scaler.scale(font) * zoom,
              closeTo(target, 1e-9),
              reason: '$name at $t, font $font',
            );
          }
        }
      }
    });

    test('the zoom follows the text size without whole-pixel steps', () {
      for (final MapEntry(key: name, value: (area, screen))
          in devices.entries) {
        final base = automaticBaseScale(
          screen,
          isIPad: name.startsWith('iPad'),
        );
        double? last;
        for (var t = 0.8; t <= 3.2; t += 0.01) {
          final zoom = automaticZoom(base: base, textScale: t, area: area);
          expect(zoom, lessThanOrEqualTo(math.max(base, t)));
          if (zoom != math.max(base, t)) continue; // The floor binds.
          expect(zoom, greaterThanOrEqualTo(last ?? 0), reason: '$name at $t');
          last = zoom;
        }
      }
      // 1.37 is not rounded to a whole device pixel (4/3 or 1.5 at DPR 3).
      expect(
        automaticZoom(base: 1.0, textScale: 1.37, area: iPhone17),
        closeTo(1.37, 1e-12),
      );
    });

    test('a zoom held at the floor is none above 1 that breaks the layout', () {
      for (final MapEntry(key: name, value: (area, screen))
          in devices.entries) {
        final base = automaticBaseScale(
          screen,
          isIPad: name.startsWith('iPad'),
        );
        for (final t in textScales) {
          final zoom = automaticZoom(base: base, textScale: t, area: area);
          if (zoom > 1) {
            expect(isPhoneLayoutSize(area / zoom), isTrue, reason: '$name $t');
          }
        }
      }
      // A phone on its side stays out of the strip, within 0.01 of upright.
      final base = automaticBaseScale(const Size(874, 402), isIPad: false);
      expect(
        automaticZoom(base: base, textScale: 1, area: iPhone17OnItsSide),
        closeTo(402 / 341, 0.01),
      );
      // Where nothing above 1 keeps a layout, the zoom is 1.
      expect(
        automaticZoom(base: 1.2, textScale: 3, area: const Size(300, 100)),
        1.0,
      );
      expect(automaticZoom(base: 1.2, textScale: 1, area: Size.zero), 1.0);
    });

    test('scalers of the same parts are equal', () {
      const a = AutomaticTextScaler(
        system: TextScaler.linear(1.5),
        base: 1.2,
        zoom: 1.4,
      );
      const same = AutomaticTextScaler(
        system: TextScaler.linear(1.5),
        base: 1.2,
        zoom: 1.4,
      );
      const other = AutomaticTextScaler(
        system: TextScaler.linear(1.5),
        base: 1.3,
        zoom: 1.4,
      );
      expect(a, same);
      expect(a.hashCode, same.hashCode);
      expect(a, isNot(other));
      // ignore: deprecated_member_use
      expect(a.textScaleFactor, closeTo(1.5 / 1.4, 1e-12));
    });

    test('Automatic is supported on an iPhone and an iPad only', () {
      expect(supportsAutomaticScale(IosDevice.iPhone), isTrue);
      expect(supportsAutomaticScale(IosDevice.iPad), isTrue);
      expect(supportsAutomaticScale(IosDevice.mac), isFalse);
      expect(supportsAutomaticScale(null), isFalse);
    });

    test('does not offer Automatic unless asked to', () {
      expect(AppScaleProvider().supportsAutomatic, isFalse);
    });

    test('defaults to Automatic only where supported', () async {
      final supported = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
        supportsAutomatic: true,
      );
      expect(supported.defaultPercentage, AppScaleProvider.automatic);
      await supported.initialize();
      expect(supported.isAutomatic, isTrue);
      expect(supported.percentage, AppScaleProvider.automatic);
      supported.dispose();
      final unsupported = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
        supportsAutomatic: false,
      );
      expect(unsupported.defaultPercentage, 100);
      await unsupported.initialize();
      expect(unsupported.isAutomatic, isFalse);
      expect(unsupported.percentage, 100);
      unsupported.dispose();
    });

    test('migrates every stored choice on every kind of device', () async {
      // stored -> (where Automatic is supported, where it is not)
      const expected = <Object?, (int, int)>{
        0: (0, 100),
        100: (100, 100),
        125: (125, 125),
        null: (0, 100),
      };
      for (final MapEntry(key: stored, value: (on, off)) in expected.entries) {
        for (final MapEntry(key: device, value: supported) in {
          IosDevice.iPhone: true,
          IosDevice.iPad: true,
          IosDevice.mac: false,
          null: false, // Android and desktop
        }.entries) {
          final scale = AppScaleProvider(
            read: () async => stored,
            write: (_) async {},
            supportsAutomatic: supportsAutomaticScale(device),
            isIPad: device == IosDevice.iPad,
          );
          await scale.initialize();
          expect(
            scale.percentage,
            supported ? on : off,
            reason: '$stored on $device',
          );
          scale.dispose();
        }
      }
    });

    test('a stored Automatic needs platform support', () async {
      final unsupported = AppScaleProvider(
        read: () async => AppScaleProvider.automatic,
        write: (_) async {},
        supportsAutomatic: false,
      );
      await unsupported.initialize();
      expect(unsupported.percentage, 100);
      expect(
        () => unsupported.setPercentage(AppScaleProvider.automatic),
        throwsArgumentError,
      );
      unsupported.dispose();
      final supported = AppScaleProvider(
        read: () async => 150,
        write: (_) async {},
        supportsAutomatic: true,
      );
      await supported.initialize();
      expect(supported.percentage, 150);
      expect(supported.scaleFactor, 1.5);
      expect(supported.automaticBase, 1.0);
      supported.dispose();
    });

    testWidgets('follows the live screen and text size', (tester) async {
      // An iPhone 17 upright.
      tester.view.devicePixelRatio = 3;
      tester.view.physicalSize = const Size(1206, 2622);
      tester.platformDispatcher.textScaleFactorTestValue = 1.0;
      addTearDown(tester.view.reset);
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final saved = <int>[];
      final scale = AppScaleProvider(
        read: () async => null,
        write: (value) async => saved.add(value),
        supportsAutomatic: true,
      );
      await scale.initialize();
      var notified = 0;
      scale.addListener(() => notified++);
      expect(scale.scaleFactor, closeTo(402 / 340, 1e-9));
      expect(scale.automaticBase, closeTo(402 / 340, 1e-9));
      tester.platformDispatcher.textScaleFactorTestValue = 33 / 17;
      await tester.pump();
      expect(scale.scaleFactor, closeTo(33 / 17, 1e-9));
      expect(scale.automaticBase, closeTo(402 / 340, 1e-9));
      expect(notified, 1);
      // Unfolded to a tablet screen: the window is the screen of an iPhone,
      // so the base goes from the phone rule to the tablet one.
      tester.platformDispatcher.textScaleFactorTestValue = 1.0;
      tester.view.physicalSize = const Size(669 * 3, 951 * 3);
      await tester.pump();
      expect(scale.automaticBase, 1.15);
      expect(scale.scaleFactor, 1.15);
      final changes = notified;
      await scale.setPercentage(100);
      expect(saved, [100]);
      expect(scale.scaleFactor, 1.0);
      expect(scale.automaticBase, 1.0);
      expect(notified, changes + 1);
      tester.platformDispatcher.textScaleFactorTestValue = 53 / 17;
      await tester.pump();
      expect(scale.scaleFactor, 1.0);
      expect(notified, changes + 1);
      await scale.setPercentage(AppScaleProvider.automatic);
      expect(scale.scaleFactor, closeTo(53 / 17, 1e-9));
      scale.dispose();
    });

    testWidgets('an iPhone\'s base is its window, not the display', (
      tester,
    ) async {
      // An iPhone 13 mini: its display reports 1080 x 2340 pixels at 3, which
      // is 360 pt, but the window is the 375 pt the app has.
      tester.view.devicePixelRatio = 3;
      tester.view.physicalSize = const Size(375 * 3, 812 * 3);
      tester.view.display.size = const Size(1080, 2340);
      tester.platformDispatcher.textScaleFactorTestValue = 1.0;
      addTearDown(tester.view.reset);
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final scale = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
        supportsAutomatic: true,
      );
      addTearDown(scale.dispose);
      expect(scale.automaticBase, closeTo(375 / 340, 1e-12));
      final width = 375 / scale.scaleFactor;
      expect(width, inExclusiveRange(330, 341));
      expect(
        deviceTypesFor(Size(width, 812 / scale.scaleFactor)).active,
        DeviceType.zune,
      );
    });

    testWidgets('an iPhone Duo\'s base follows the fold', (tester) async {
      tester.view.devicePixelRatio = 2;
      tester.view.physicalSize = const Size(466 * 2, 678 * 2);
      tester.platformDispatcher.textScaleFactorTestValue = 1.0;
      addTearDown(tester.view.reset);
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final scale = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
        supportsAutomatic: true,
      );
      addTearDown(scale.dispose);
      expect(scale.automaticBase, closeTo(466 / 340, 1e-12));
      tester.view.physicalSize = const Size(669 * 2, 951 * 2);
      await tester.pump();
      expect(scale.automaticBase, 1.15);
      tester.view.physicalSize = const Size(466 * 2, 678 * 2);
      await tester.pump();
      expect(scale.automaticBase, closeTo(466 / 340, 1e-12));
    });

    testWidgets('an iPad\'s base is its display in every Split View window', (
      tester,
    ) async {
      // An iPad Air 11-inch: 1640 x 2360 px at 2, which is 820 x 1180 pt. Its
      // base is below the clamp, so a display size that is not converted from
      // pixels to points (1640 / 680 is clamped to 1.35) would show.
      tester.view.devicePixelRatio = 2;
      tester.view.display.size = const Size(1640, 2360);
      tester.view.physicalSize = const Size(1640, 2360);
      addTearDown(tester.view.reset);
      final scale = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
        supportsAutomatic: true,
        isIPad: true,
      );
      addTearDown(scale.dispose);
      var notified = 0;
      scale.addListener(() => notified++);
      const base = 820 / 680;
      expect(scale.automaticBase, closeTo(base, 1e-12));
      for (final width in [320.0, 507.0, 678.0, 820.0]) {
        tester.view.physicalSize = Size(width * 2, 2360);
        await tester.pump();
        expect(scale.automaticBase, closeTo(base, 1e-12), reason: '$width');
        expect(scale.scaleFactor, closeTo(base, 1e-12), reason: '$width');
      }
      expect(notified, 0);
    });

    testWidgets('an iPad without a usable display uses its window', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 2;
      tester.view.physicalSize = const Size(2 * 834, 2 * 1194);
      tester.view.display.size = Size.zero;
      addTearDown(tester.view.reset);
      final scale = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
        supportsAutomatic: true,
        isIPad: true,
      );
      addTearDown(scale.dispose);
      expect(scale.automaticBase, closeTo(834 / 680, 1e-12));
      tester.view.display.size = const Size(-100, 200);
      tester.view.physicalSize = const Size(2 * 744, 2 * 1133);
      await tester.pump();
      expect(scale.automaticBase, 1.15);
      expect(tester.takeException(), isNull);
    });

    testWidgets('an invalid device pixel ratio gives no zoom', (tester) async {
      tester.view.devicePixelRatio = 0;
      tester.view.physicalSize = const Size(1206, 2622);
      addTearDown(tester.view.reset);
      final scale = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
        supportsAutomatic: true,
      );
      addTearDown(scale.dispose);
      expect(scale.scaleFactor, 1.0);
      expect(scale.automaticBase, 1.0);
      // The ratio changing under it, to a valid one and back, is as safe.
      tester.view.devicePixelRatio = 3;
      expect(scale.scaleFactor, closeTo(402 / 340, 1e-9));
      tester.view.devicePixelRatio = 0;
      expect(scale.scaleFactor, 1.0);
      tester.view.devicePixelRatio = 3;
    });

    testWidgets('a disposed scale ignores metric and text size changes', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 3;
      tester.view.physicalSize = const Size(1206, 2622);
      tester.platformDispatcher.textScaleFactorTestValue = 1.0;
      addTearDown(tester.view.reset);
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final scale = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
        supportsAutomatic: true,
      );
      var notified = 0;
      scale.addListener(() => notified++);
      scale.dispose();
      tester.platformDispatcher.textScaleFactorTestValue = 2.0;
      tester.view.physicalSize = const Size(1179, 2556);
      await tester.pump();
      expect(notified, 0);
      expect(tester.takeException(), isNull);
    });

    test('the tablet clamps meet at 782 and 918 pt', () {
      double base(double side) =>
          automaticBaseScale(Size(side, side * 1.4), isIPad: true);
      expect(base(781), 1.15);
      expect(base(782), closeTo(1.15, 1e-12));
      expect(base(783), greaterThan(1.15));
      expect(base(850), closeTo(1.25, 1e-12));
      expect(base(917), lessThan(1.35));
      expect(base(918), closeTo(1.35, 1e-12));
      expect(base(919), 1.35);
    });

    test('a screen that is not a size gives a base of 1', () {
      for (final screen in [
        const Size(-400, -800),
        const Size(400, -800),
        const Size(0, 800),
        const Size(double.nan, 800),
        const Size(double.infinity, 800),
      ]) {
        expect(automaticBaseScale(screen, isIPad: false), 1.0);
        expect(automaticBaseScale(screen, isIPad: true), 1.0);
      }
    });

    test('a text size without a limit does not hold the search up', () {
      for (final t in [1e16, 1e300, double.infinity, double.nan]) {
        final zoom = automaticZoom(base: 1.2, textScale: t, area: iPhone17);
        expect(zoom, isNotNaN);
        expect(zoom, inInclusiveRange(1.0, 402 / 121));
        if (zoom > 1) expect(isPhoneLayoutSize(iPhone17 / zoom), isTrue);
      }
      expect(
        automaticZoom(base: 1.2, textScale: 3, area: const Size(double.nan, 5)),
        1.0,
      );
      expect(automaticZoom(base: 1.2, textScale: 1e16, area: Size.zero), 1.0);
    });
  });
}
