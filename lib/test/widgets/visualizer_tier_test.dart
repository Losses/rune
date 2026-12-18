import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/providers/visualizer_lab.dart';
import 'package:rune/providers/visualizer_scenes.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/screens/settings_laboratory/widgets/settings/visualizer_tier_settings.dart';
import 'package:rune/widgets/settings/settings_box_combo_box.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/widgets/visualizer/lab/lab_data.dart';
import 'package:rune/widgets/visualizer/lab/lab_overlay.dart';
import 'package:rune/widgets/visualizer/lab/lab_pip_layout.dart';
import 'package:rune/widgets/visualizer/lab/lab_views.dart';
import 'package:rune/widgets/visualizer/visualizer_controller.dart';

class _InMemorySettings implements SettingsManager {
  final Map<String, Object?> _data = {};

  @override
  Future<T?> getValue<T>(String key) async => _data[key] as T?;

  @override
  Future<void> setValue<T>(String key, T value) async {
    _data[key] = value;
  }

  @override
  Future<void> removeValue<T>(String key) async {
    _data.remove(key);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeLab extends ChangeNotifier implements VisualizerLabProvider {
  @override
  final now = ValueNotifier<VisualizerLabNow?>(
    const VisualizerLabNow(
      effects: VisualizerLabEffects(cut: [], lens: []),
    ),
  );

  @override
  final timeline = ValueNotifier<LabTimelineData>(LabTimelineData(length: 180));

  @override
  final rowsModel = LabRowsModel();

  @override
  bool get peeking => false;

  @override
  double? cardsHeight;

  @override
  double? sceneWidth;

  @override
  LabPipLayout pipLayout = const LabPipLayout();

  @override
  double? get labelWidth => null;

  @override
  void setBodyShown(bool value) {}

  @override
  void setPeeking(bool peeking) {}

  @override
  void play(VisualizerLabCommand command, {String? markLabel}) {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScenes extends ChangeNotifier implements VisualizerScenesProvider {
  @override
  List<VisualizerScene> get scenes => const [];

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  group('VisualizerTierProvider & TierProfile', () {
    test('t0 budget strictly constrains scale, fps, passes, and bloom', () {
      final t0 = TierProfile.forTier(VisualizerTier.t0);
      final t1 = TierProfile.forTier(VisualizerTier.t1);
      final t2 = TierProfile.forTier(VisualizerTier.t2);
      final t3 = TierProfile.forTier(VisualizerTier.t3);

      expect(t0.renderScale, 0.50);
      expect(t0.targetFps, 30);
      expect(t0.supportsAbTimeSlicing, isTrue);
      expect(t0.usesGlInternalHalfRes, isTrue);
      expect(t0.maxWidth, 1024);
      expect(t0.maxHeight, 768);
      expect(t0.bloomLevels, 0);
      expect(t0.maxRaymarchSteps, 16);
      expect(t0.enableTrailPasses, isFalse);
      expect(t0.enableDoF, isFalse);
      expect(t0.enableHdrPipeline, isFalse);
      expect(t0.maxPassCount, 2);

      expect(t1.renderScale, 0.50);
      expect(t1.targetFps, 30);
      expect(t1.supportsAbTimeSlicing, isFalse);
      expect(t1.usesGlInternalHalfRes, isTrue);
      expect(t1.maxWidth, 1920);
      expect(t1.maxHeight, 1080);
      expect(t1.bloomLevels, 0);
      expect(t1.enableHdrPipeline, isFalse);

      expect(t2.targetFps, 60);
      expect(t2.maxWidth, 1600);
      expect(t2.maxHeight, 900);
      expect(t2.enableHdrPipeline, isTrue);

      expect(t3.renderScale, 1.0);
      expect(t3.maxWidth, 1920);
      expect(t3.maxHeight, 1080);
      expect(t3.targetFps, 60);
      expect(t3.bloomLevels, greaterThan(0));
      expect(t3.maxRaymarchSteps, greaterThan(t0.maxRaymarchSteps));
      expect(t3.enableTrailPasses, isTrue);
      expect(t3.enableHdrPipeline, isTrue);
    });

    test('each tier maps to its Rust device tier on the wire', () {
      for (final (tier, wire) in [
        (VisualizerTier.t0, VisualizerDeviceTier.t0),
        (VisualizerTier.t1, VisualizerDeviceTier.t1),
        (VisualizerTier.t2, VisualizerDeviceTier.t2),
        (VisualizerTier.t3, VisualizerDeviceTier.t3),
      ]) {
        expect(tier.wireTier, wire);
      }
      const request = SetVisualizerViewportRequest(
        width: 640,
        height: 480,
        quality: 0.5,
        tier: VisualizerDeviceTier.t0,
      );
      expect(
        SetVisualizerViewportRequest.bincodeDeserialize(
          request.bincodeSerialize(),
        ),
        request,
      );
    });

    test('resolveRenderSize caps below tier budget and preserves aspect ratio', () {
      const uhd = Size(3840, 2160);
      expect(TierProfile.t0Profile.resolveRenderSize(uhd, 1.0), (1024, 576));
      expect(TierProfile.t1Profile.resolveRenderSize(uhd, 1.0), (1920, 1080));
      expect(TierProfile.t2Profile.resolveRenderSize(uhd, 1.0), (1600, 900));
      expect(TierProfile.t3Profile.resolveRenderSize(uhd, 1.0), (1920, 1080));

      const fhdHiDpi = Size(1920, 1080);
      expect(TierProfile.t3Profile.resolveRenderSize(fhdHiDpi, 2.0), (
        1920,
        1080,
      ));

      const portrait = Size(400, 900);
      final (pw, ph) = TierProfile.t0Profile.resolveRenderSize(portrait, 3.0);
      expect(pw, lessThanOrEqualTo(1024));
      expect(ph, lessThanOrEqualTo(768));
      expect(pw.isEven, isTrue);
      expect(ph.isEven, isTrue);
      expect((pw / ph - 400 / 900).abs(), lessThan(0.02));
    });

    test('T0 AB-slicing allowlists only the 8 downscaled native GL scenes', () {
      final t0 = TierProfile.t0Profile;
      final t1 = TierProfile.t1Profile;
      final t2 = TierProfile.t2Profile;

      const abSlicedScenes = [
        'armillary',
        'bellamy',
        'crt_wall',
        'emoji_tunnel',
        'growth',
        'neon_street',
        'paperclip',
        'torii_sea',
      ];
      for (final scene in abSlicedScenes) {
        expect(t0.usesAbTimeSlicingForScene(scene), isTrue, reason: 'T0 $scene');
        expect(t1.usesAbTimeSlicingForScene(scene), isFalse, reason: 'T1 $scene');
        expect(t2.usesAbTimeSlicingForScene(scene), isFalse, reason: 'T2 $scene');
      }

      // Hyphenated, builtin-prefixed, mixed-case, spaced, and whitespace-padded forms.
      for (final variant in [
        'crt-wall',
        'emoji-tunnel',
        'neon-street',
        'torii-sea',
        'builtin:torii_sea',
        'builtin:crt-wall',
        'builtin:CRT Wall',
        'builtin: torii_sea',
        'Torii Sea',
        '  Builtin:Torii-Sea  ',
        'ARMILLARY',
      ]) {
        expect(t0.usesAbTimeSlicingForScene(variant), isTrue, reason: variant);
        expect(t1.usesAbTimeSlicingForScene(variant), isFalse, reason: variant);
      }

      // 1:1 native GL scenes, CPU/unknown scenes, empty, and null must be false.
      for (final excluded in [
        'meadow',
        'builtin:meadow',
        'validation',
        'VALIDATION',
        'aquarium',
        'city_craft',
        'endless_subway',
        'milkdrop',
        'spectrum',
        'cpu_bars',
        '',
        '   ',
      ]) {
        expect(
          t0.usesAbTimeSlicingForScene(excluded),
          isFalse,
          reason: 'T0 $excluded must stay on 30 fps pacing',
        );
        expect(t1.usesAbTimeSlicingForScene(excluded), isFalse);
      }
      expect(t0.usesAbTimeSlicingForScene(null), isFalse);
      expect(t1.targetFps, 30);
    });

    test('even-dimension clamping rounds odd sizes down to even >= 2', () {
      expect(clampRuneGlDimension(641), 640);
      expect(clampRuneGlDimension(481), 480);
      expect(clampRuneGlDimension(640), 640);
      expect(clampRuneGlDimension(480), 480);
      expect(clampRuneGlDimension(1), 2);
      expect(clampRuneGlDimension(0), 2);
      expect(clampRuneGlDimension(-1), 2);
      expect(clampRuneGlDimension(-100), 2);
      expect(clampRuneGlDimension(3), 2);
      expect(clampRuneGlDimension(8193), 8192);
      expect(clampRuneGlDimension(8191), 8190);

      const oddSize = Size(641, 481);
      for (final tier in VisualizerTier.values) {
        final (w, h) = TierProfile.forTier(tier).resolveRenderSize(oddSize, 1.0);
        expect(w.isEven, isTrue, reason: '$tier width $w must be even');
        expect(h.isEven, isTrue, reason: '$tier height $h must be even');
      }
    });

    test('every tier draws at a rate a 60 Hz screen shows evenly', () {
      for (final tier in VisualizerTier.values) {
        final fps = TierProfile.forTier(tier).targetFps;
        expect(60 % fps, 0, reason: '$tier draws $fps fps');
      }
    });

    test('persists manual tier override and clears cleanly back to Auto', () async {
      final settings = _InMemorySettings();
      final provider = VisualizerTierProvider(
        settingsManager: settings,
        autoLoad: false,
      );
      provider.setAutoTierForTesting(VisualizerTier.t1);

      expect(provider.overrideTier, isNull);
      expect(provider.effectiveTier, VisualizerTier.t1);

      await provider.setOverride(VisualizerTier.t0);
      expect(provider.overrideTier, VisualizerTier.t0);
      expect(provider.effectiveTier, VisualizerTier.t0);
      expect(await settings.getValue<String>(kVisualizerTierOverrideKey), 't0');

      await provider.setOverride(null);
      expect(provider.overrideTier, isNull);
      expect(provider.effectiveTier, VisualizerTier.t1);
      expect(await settings.getValue<String>(kVisualizerTierOverrideKey), isNull);
    });
  });

  // The Laboratory page's choices are short names (Automatic, Enable, Up to
  // 40 Items); the tiers read the same way, and the description says which
  // one Automatic picks.
  group('Laboratory tier setting', () {
    testWidgets('lists the tiers by name and sets the one picked', (
      tester,
    ) async {
      final tierProvider = VisualizerTierProvider(
        settingsManager: _InMemorySettings(),
        autoLoad: false,
      )..setAutoTierForTesting(VisualizerTier.t2);

      await tester.pumpWidget(
        ChangeNotifierProvider<VisualizerTierProvider>.value(
          value: tierProvider,
          child: const FluentApp(
            home: ScaffoldPage(content: VisualizerTierSettings()),
          ),
        ),
      );
      await tester.pump();

      expect(find.textContaining('Automatic mode uses Medium.'), findsOneWidget);
      expect(find.text('Automatic'), findsOneWidget);

      await tester.tap(
        find.descendant(
          of: find.byType(SettingsBoxComboBox<String>),
          matching: find.byType(ComboBox<String>),
        ),
      );
      await tester.pumpAndSettle();
      for (final name in ['Automatic', 'Ultra Light', 'Low', 'Medium', 'High']) {
        expect(find.text(name), findsWidgets, reason: name);
      }
      await tester.tap(find.text('Ultra Light').last);
      await tester.pumpAndSettle();
      expect(tierProvider.overrideTier, VisualizerTier.t0);
    });
  });

  group('LabPlayBody Tier switcher', () {
    testWidgets('switches VisualizerTierProvider override live in Lab Play card', (
      tester,
    ) async {
      tester.view.physicalSize = const Size(1400, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);

      final settings = _InMemorySettings();
      final tierProvider = VisualizerTierProvider(
        settingsManager: settings,
        autoLoad: false,
      )..setAutoTierForTesting(VisualizerTier.t2);

      final lab = _FakeLab();
      final controller = VisualizerController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<VisualizerLabProvider>.value(value: lab),
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: _FakeScenes(),
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(
              value: tierProvider,
            ),
            ChangeNotifierProvider(
              create: (_) => ScreenSizeProvider.withWriter(null, (_) async {}),
            ),
          ],
          child: FluentApp(
            home: LabBody(controller: controller),
          ),
        ),
      );
      await tester.pump();

      expect(find.text('Tier'), findsOneWidget);
      expect(find.text('T0'), findsOneWidget);
      expect(find.text('T3'), findsOneWidget);
      expect(tierProvider.effectiveTier, VisualizerTier.t2);

      await tester.tap(find.text('T0'));
      await tester.pumpAndSettle();
      expect(tierProvider.overrideTier, VisualizerTier.t0);
      expect(tierProvider.effectiveTier, VisualizerTier.t0);
      expect(find.text('T0  scale 0.50  30 fps'), findsOneWidget);

      await tester.tap(find.text('T3'));
      await tester.pumpAndSettle();
      expect(tierProvider.overrideTier, VisualizerTier.t3);
      expect(tierProvider.effectiveTier, VisualizerTier.t3);
    });
  });
}
