import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/providers/visualizer_lab.dart';
import 'package:rune/providers/visualizer_scenes.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/screens/settings_laboratory/widgets/settings/visualizer_tier_settings.dart';
import 'package:rune/widgets/settings/settings_box_combo_box.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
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

      expect(t0.renderScale, 0.35);
      // Every third refresh of a 60 Hz screen.
      expect(t0.targetFps, 20);
      expect(t0.maxWidth, 640);
      expect(t0.maxHeight, 480);
      expect(t0.bloomLevels, 0);
      expect(t0.maxRaymarchSteps, 16);
      expect(t0.enableTrailPasses, isFalse);
      expect(t0.enableDoF, isFalse);
      expect(t0.enableHdrPipeline, isFalse);
      expect(t0.maxPassCount, 2);

      expect(t1.renderScale, 0.55);
      expect(t1.targetFps, 30);
      expect(t1.maxWidth, 960);
      expect(t1.maxHeight, 540);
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

    test('resolveRenderSize caps below 1080p and preserves aspect ratio', () {
      const uhd = Size(3840, 2160);
      expect(TierProfile.t0Profile.resolveRenderSize(uhd, 1.0), (640, 360));
      expect(TierProfile.t1Profile.resolveRenderSize(uhd, 1.0), (960, 540));
      expect(TierProfile.t2Profile.resolveRenderSize(uhd, 1.0), (1600, 900));
      expect(TierProfile.t3Profile.resolveRenderSize(uhd, 1.0), (1920, 1080));

      const fhdHiDpi = Size(1920, 1080);
      expect(TierProfile.t3Profile.resolveRenderSize(fhdHiDpi, 2.0), (
        1920,
        1080,
      ));

      const portrait = Size(400, 900);
      final (pw, ph) = TierProfile.t0Profile.resolveRenderSize(portrait, 3.0);
      expect(pw, lessThanOrEqualTo(640));
      expect(ph, lessThanOrEqualTo(480));
      expect((pw / ph - 400 / 900).abs(), lessThan(0.02));
    });

    test('PassSpec selects liteShaderAsset for T0/T1 and full shader for T2/T3', () {
      for (final spec in [
        SceneRegistry.armillary,
        SceneRegistry.crtWall,
        SceneRegistry.emojiTunnel,
        SceneRegistry.growth,
        SceneRegistry.neonStreet,
        SceneRegistry.toriiSea,
      ]) {
        final hasLite = spec.passes.any((p) => p.liteShaderAsset != null);
        expect(hasLite, isTrue, reason: '${spec.id} should define a lite pass');
        for (final pass in spec.passes) {
          if (pass.liteShaderAsset != null) {
            expect(
              pass.shaderAssetForTier(VisualizerTier.t0),
              pass.t0ShaderAsset ?? pass.liteShaderAsset,
            );
            expect(
              pass.shaderAssetForTier(VisualizerTier.t1),
              pass.liteShaderAsset,
            );
            expect(pass.shaderAssetForTier(VisualizerTier.t2), pass.shaderAsset);
            expect(pass.shaderAssetForTier(VisualizerTier.t3), pass.shaderAsset);
          }
        }
      }
    });

    test('Neon Street, CRT Wall and Torii Sea run their own T0 shaders on T0 alone', () {
      const dir = 'lib/shaders/visualizer';
      for (final (spec, name) in [
        (SceneRegistry.neonStreet, 'neon_street_street'),
        (SceneRegistry.crtWall, 'crt_wall_view'),
        (SceneRegistry.toriiSea, 'torii_sea'),
      ]) {
        final pass = spec.passes.singleWhere((p) => p.t0ShaderAsset != null);
        expect(
          pass.shaderAssetForTier(VisualizerTier.t0),
          '$dir/${name}_t0.frag',
        );
        expect(
          pass.shaderAssetForTier(VisualizerTier.t1),
          '$dir/${name}_lite.frag',
        );
        expect(pass.shaderAssetForTier(VisualizerTier.t2), '$dir/$name.frag');
      }
    });

    test('every tier draws at a rate a 60 Hz screen shows evenly', () {
      for (final tier in VisualizerTier.values) {
        final fps = TierProfile.forTier(tier).targetFps;
        expect(60 % fps, 0, reason: '$tier draws $fps fps');
      }
    });

    test('CRT Wall and Emoji Tunnel draw at 0.75 scale on T0 alone', () {
      for (final spec in [SceneRegistry.crtWall, SceneRegistry.emojiTunnel]) {
        final view = spec.passes.singleWhere((p) => p.id == 'out');
        expect(view.scaleForTier(VisualizerTier.t0), 0.75, reason: spec.id);
        for (final tier in [
          VisualizerTier.t1,
          VisualizerTier.t2,
          VisualizerTier.t3,
        ]) {
          expect(view.scaleForTier(tier), 1.0, reason: spec.id);
        }
      }
      final armillary = SceneRegistry.armillary.passes.single;
      expect(armillary.scaleForTier(VisualizerTier.t0), armillary.scale);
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
      expect(find.text('T0  scale 0.35  20 fps'), findsOneWidget);

      await tester.tap(find.text('T3'));
      await tester.pumpAndSettle();
      expect(tierProvider.overrideTier, VisualizerTier.t3);
      expect(tierProvider.effectiveTier, VisualizerTier.t3);
    });
  });
}
