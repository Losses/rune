import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/providers/app_scale.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/widgets/app_viewport.dart';

void main() {
  testWidgets(
    'scales layout, metrics and hit testing while retaining navigator and input',
    (tester) async {
      final scale = AppScaleProvider(
        read: () async => null,
        write: (_) async {},
      );
      final navigator = GlobalKey<NavigatorState>();
      final field = GlobalKey();
      final controller = TextEditingController();
      final focus = FocusNode();
      var taps = 0;
      late MediaQueryData media;
      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: scale,
          child: FluentApp(
            navigatorKey: navigator,
            builder: (context, child) => AppViewport(child: child!),
            home: Builder(
              builder: (context) {
                media = MediaQuery.of(context);
                return Column(
                  children: [
                    GestureDetector(
                      onTap: () => taps++,
                      child: const SizedBox(
                        width: 100,
                        height: 40,
                        child: Text('tap'),
                      ),
                    ),
                    SizedBox(
                      width: 200,
                      child: TextBox(
                        key: field,
                        controller: controller,
                        focusNode: focus,
                      ),
                    ),
                  ],
                );
              },
            ),
          ),
        ),
      );
      await tester.tap(find.text('tap'));
      await tester.tap(find.byKey(field));
      await tester.enterText(find.byKey(field), 'hello');
      controller.value = const TextEditingValue(
        text: 'hello',
        selection: TextSelection.collapsed(offset: 5),
        composing: TextRange(start: 0, end: 5),
      );
      tester.view.physicalSize = const Size(1600, 1200);
      tester.view.devicePixelRatio = 2;
      tester.view.viewInsets = const FakeViewPadding(bottom: 200);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetViewInsets);
      await tester.pump();
      final nav = navigator.currentState;
      final editable = tester.state<EditableTextState>(
        find.byType(EditableText),
      );
      await scale.setPercentage(200);
      await tester.pumpAndSettle();
      expect(media.size, const Size(400, 300));
      expect(media.devicePixelRatio, 4);
      expect(navigator.currentState, same(nav));
      expect(
        tester.state<EditableTextState>(find.byType(EditableText)),
        same(editable),
      );
      expect(focus.hasFocus, isTrue);
      expect(controller.text, 'hello');
      expect(controller.value.composing, const TextRange(start: 0, end: 5));
      expect(media.viewInsets.bottom, 50);
      tester.view.devicePixelRatio = 4;
      tester.view.physicalSize = const Size(2400, 1600);
      tester.view.viewInsets = const FakeViewPadding(bottom: 400);
      await tester.pump();
      expect(media.size, const Size(300, 200));
      expect(media.viewInsets.bottom, 50);
      expect(navigator.currentState, same(nav));
      expect(
        tester.state<EditableTextState>(find.byType(EditableText)),
        same(editable),
      );
      expect(focus.hasFocus, isTrue);
      expect(controller.value.composing, const TextRange(start: 0, end: 5));
      final inputGeometry = tester.testTextInput.log.lastWhere(
        (call) => call.method == 'TextInput.setEditableSizeAndTransform',
      );
      final transform = (inputGeometry.arguments as Map)['transform'] as List;
      expect(transform[0], 2.0);
      expect(transform[5], 2.0);
      await tester.tap(find.text('tap'));
      expect(taps, 2);
      await tester.pumpWidget(const SizedBox());
      focus.dispose();
      controller.dispose();
      scale.dispose();
    },
  );
  testWidgets('scales geometric metrics and follows window DPR and zero size', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 2;
    tester.view.physicalSize = const Size(1600, 1200);
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final scale = AppScaleProvider(read: () async => 200, write: (_) async {});
    await scale.initialize();
    final screen = ScreenSizeProvider.withWriter(scale, (_) async {});
    const scaler = TextScaler.linear(1.7);
    late MediaQueryData metrics;
    await tester.pumpWidget(
      ChangeNotifierProvider.value(
        value: scale,
        child: MediaQuery(
          data: const MediaQueryData(
            devicePixelRatio: 2,
            textScaler: scaler,
            padding: EdgeInsets.all(20),
            viewPadding: EdgeInsets.all(30),
            viewInsets: EdgeInsets.only(bottom: 80),
            systemGestureInsets: EdgeInsets.all(12),
            displayFeatures: [
              ui.DisplayFeature(
                bounds: Rect.fromLTWH(100, 20, 10, 400),
                type: ui.DisplayFeatureType.hinge,
                state: ui.DisplayFeatureState.postureFlat,
              ),
            ],
            displayCornerRadii: BorderRadius.all(Radius.circular(16)),
          ),
          child: AppViewport(
            child: Builder(
              builder: (context) {
                metrics = MediaQuery.of(context);
                return const SizedBox.expand();
              },
            ),
          ),
        ),
      ),
    );
    expect(metrics.size, screen.screenSize);
    expect(metrics.padding, const EdgeInsets.all(10));
    expect(metrics.viewPadding, const EdgeInsets.all(15));
    expect(metrics.viewInsets.bottom, 40);
    expect(metrics.systemGestureInsets, const EdgeInsets.all(6));
    expect(
      metrics.displayFeatures.single.bounds,
      const Rect.fromLTWH(50, 10, 5, 200),
    );
    expect(
      metrics.displayCornerRadii,
      const BorderRadius.all(Radius.circular(8)),
    );
    expect(metrics.textScaler, same(scaler));
    tester.view.devicePixelRatio = 4;
    await tester.pump();
    expect(metrics.size, screen.screenSize);
    tester.view.physicalSize = Size.zero;
    await tester.pump();
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    screen.dispose();
    scale.dispose();
  });
  testWidgets('Automatic replaces the system text scaler', (tester) async {
    tester.view.devicePixelRatio = 3;
    tester.view.physicalSize = const Size(1206, 2622);
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    // An iPhone 17: the base is 402 / 340.
    const base = 402 / 340;
    for (final (textScale, automatic) in [
      (14 / 17, true),
      (1.0, true),
      (19 / 17, true),
      (21 / 17, true),
      (47 / 17, true),
      (21 / 17, false),
    ]) {
      tester.platformDispatcher.textScaleFactorTestValue = textScale;
      final scaler = TextScaler.linear(textScale);
      final scale = AppScaleProvider(
        read: () async => automatic ? AppScaleProvider.automatic : 125,
        write: (_) async {},
        supportsAutomatic: true,
      );
      await scale.initialize();
      late MediaQueryData media;
      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: scale,
          child: MediaQuery(
            data: MediaQueryData(textScaler: scaler),
            child: AppViewport(
              child: Builder(
                builder: (context) {
                  media = MediaQuery.of(context);
                  return const SizedBox.expand();
                },
              ),
            ),
          ),
        ),
      );
      final reason = 'text scale $textScale, automatic $automatic';
      if (automatic) {
        // Small text is the base times the system's, text larger than the
        // base follows the system's, whatever the zoom is.
        expect(scale.scaleFactor, closeTo(math.max(base, textScale), 1e-9));
        final system = 17 * textScale;
        expect(
          media.textScaler.scale(17) * scale.scaleFactor,
          closeTo(math.max(base * math.min(17, system), system), 1e-9),
          reason: reason,
        );
      } else {
        expect(media.textScaler, same(scaler), reason: reason);
      }
      await tester.pumpWidget(const SizedBox());
      scale.dispose();
    }
  });

  Future<(double, double, double)> openAutomatic(
    WidgetTester tester,
    TextScaler system,
  ) async {
    // An iPhone SE-like window on its side, 341.5 pt high: its base is a
    // little over 1, and nothing above 1 keeps a layout, so the floor holds
    // the zoom at 1.
    tester.view.devicePixelRatio = 2;
    tester.view.physicalSize = const Size(1400, 683);
    tester.platformDispatcher.textScaleFactorTestValue = 1.0;
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final scale = AppScaleProvider(
      read: () async => null,
      write: (_) async {},
      supportsAutomatic: true,
    );
    addTearDown(scale.dispose);
    await scale.initialize();
    late MediaQueryData media;
    await tester.pumpWidget(
      ChangeNotifierProvider.value(
        value: scale,
        child: MediaQuery(
          data: MediaQueryData(textScaler: system),
          child: AppViewport(
            child: Builder(
              builder: (context) {
                media = MediaQuery.of(context);
                return const SizedBox.expand();
              },
            ),
          ),
        ),
      ),
    );
    return (
      scale.automaticBase,
      scale.scaleFactor,
      media.textScaler.scale(17) * scale.scaleFactor,
    );
  }

  testWidgets('text reaches its size while the floor holds the zoom at 1', (
    tester,
  ) async {
    final (base, zoom, font) = await openAutomatic(
      tester,
      TextScaler.linear(1.0),
    );
    expect(base, closeTo(341.5 / 340, 1e-12));
    expect(zoom, 1.0);
    expect(font, closeTo(17 * base, 1e-9));
  });

  testWidgets('Automatic sizes text by a system scaler that is not linear', (
    tester,
  ) async {
    final (base, zoom, font) = await openAutomatic(tester, _Stepped());
    expect(zoom, 1.0);
    // The system makes 17 into 27.5, which is more than the base makes it.
    expect(font, closeTo(math.max(base * math.min(17, 27.5), 27.5), 1e-9));
  });
}

/// A system text scaler that is not a factor: 1.5 times and 2 more.
class _Stepped extends TextScaler {
  @override
  double scale(double fontSize) => fontSize * 1.5 + 2;

  @override
  // Required by TextScaler, which deprecates it.
  // ignore: deprecated_member_use
  double get textScaleFactor => 1.5;
}
