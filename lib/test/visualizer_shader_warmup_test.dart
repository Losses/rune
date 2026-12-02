import 'package:flutter_test/flutter_test.dart';

import 'package:rune/constants/configurations.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/shader_warmup.dart';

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

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  VisualizerShaderWarmup recordingWarmup(
    _InMemorySettings settings,
    List<String> compiled,
  ) {
    final warmup = VisualizerShaderWarmup.forTesting(settings);
    warmup.pauseBetweenShaders = Duration.zero;
    warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
      compiled.add(asset);
    };
    return warmup;
  }

  group('shader asset collection', () {
    test('the top tier warms composite, bloom, and every scene pass', () {
      final assets = VisualizerShaderWarmup.shaderAssetsForTier(
        VisualizerTier.t3,
        const {},
      );
      expect(assets.first, kCompositeShaderAsset);
      expect(assets, containsAll([kBloomShaderAsset, kBloomUpShaderAsset]));
      for (final spec in SceneRegistry.all) {
        for (final pass in spec.passes) {
          expect(
            assets,
            contains(pass.shaderAssetForTier(VisualizerTier.t3)),
            reason: spec.id,
          );
        }
      }
      // Deduplicated while keeping the collection order.
      expect(assets.length, assets.toSet().length);
    });

    test('lower tiers skip the bloom and the passes above their minTier', () {
      final t0 = VisualizerShaderWarmup.shaderAssetsForTier(
        VisualizerTier.t0,
        const {},
      );
      expect(t0, isNot(contains(kBloomShaderAsset)));
      expect(t0, isNot(contains(kBloomUpShaderAsset)));
      // The T0 shader replaces the lite and full variants.
      expect(t0, contains('lib/shaders/visualizer/torii_sea_t0.frag'));
      expect(t0, isNot(contains('lib/shaders/visualizer/torii_sea.frag')));
      expect(t0, isNot(contains('lib/shaders/visualizer/torii_sea_lite.frag')));

      // Growth's depth and DoF passes need T2.
      final t1 = VisualizerShaderWarmup.shaderAssetsForTier(
        VisualizerTier.t1,
        const {},
      );
      expect(t1, isNot(contains('lib/shaders/visualizer/growth_depth.frag')));
      expect(t1, isNot(contains('lib/shaders/visualizer/growth_dof.frag')));
      expect(t1, contains('lib/shaders/visualizer/growth_view_lite.frag'));
    });

    test('a disabled scene leaves its shaders out', () {
      final assets = VisualizerShaderWarmup.shaderAssetsForTier(
        VisualizerTier.t3,
        const {'builtin:Neon Street'},
      );
      expect(
        assets,
        isNot(contains('lib/shaders/visualizer/neon_street_street.frag')),
      );
      expect(
        assets,
        isNot(contains('lib/shaders/visualizer/neon_street_grade.frag')),
      );
      expect(assets, contains('lib/shaders/visualizer/torii_sea.frag'));
    });
  });

  group('start and cancel', () {
    test('cancel stops the remaining shaders and does not persist', () async {
      final settings = _InMemorySettings();
      final compiled = <String>[];
      final warmup = VisualizerShaderWarmup.forTesting(settings);
      warmup.pauseBetweenShaders = Duration.zero;
      warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
        compiled.add(asset);
        // The scan ended while the first shader compiled.
        warmup.cancel();
      };
      await warmup.start(
        tier: VisualizerTier.t3,
        disabledScenePaths: const {},
        buildSignature: 'build-a',
      );
      final all = VisualizerShaderWarmup.shaderAssetsForTier(
        VisualizerTier.t3,
        const {},
      );
      expect(compiled, isNotEmpty);
      expect(compiled.length, lessThan(all.length));
      expect(
        await settings.getValue<String>(kVisualizerShadersWarmedKey),
        isNull,
      );
    });

    test(
      'finishing all shaders persists the signature; a second start is a no-op',
      () async {
        final settings = _InMemorySettings();
        final compiled = <String>[];
        final warmup = recordingWarmup(settings, compiled);
        await warmup.start(
          tier: VisualizerTier.t3,
          disabledScenePaths: const {},
          buildSignature: 'build-a',
        );
        final all = VisualizerShaderWarmup.shaderAssetsForTier(
          VisualizerTier.t3,
          const {},
        );
        expect(compiled, all);
        expect(
          await settings.getValue<String>(kVisualizerShadersWarmedKey),
          'build-a:t3',
        );

        compiled.clear();
        await warmup.start(
          tier: VisualizerTier.t3,
          disabledScenePaths: const {},
          buildSignature: 'build-a',
        );
        expect(compiled, isEmpty);
      },
    );

    test(
      'changing the tier or the build signature re-runs the warmup',
      () async {
        final settings = _InMemorySettings();
        final compiled = <String>[];
        final warmup = recordingWarmup(settings, compiled);
        await warmup.start(
          tier: VisualizerTier.t3,
          disabledScenePaths: const {},
          buildSignature: 'build-a',
        );
        expect(
          await settings.getValue<String>(kVisualizerShadersWarmedKey),
          'build-a:t3',
        );

        compiled.clear();
        await warmup.start(
          tier: VisualizerTier.t2,
          disabledScenePaths: const {},
          buildSignature: 'build-a',
        );
        expect(compiled, isNotEmpty);
        expect(
          await settings.getValue<String>(kVisualizerShadersWarmedKey),
          'build-a:t2',
        );

        compiled.clear();
        await warmup.start(
          tier: VisualizerTier.t2,
          disabledScenePaths: const {},
          buildSignature: 'build-b',
        );
        expect(compiled, isNotEmpty);
        expect(
          await settings.getValue<String>(kVisualizerShadersWarmedKey),
          'build-b:t2',
        );
      },
    );

    test(
      'one failing shader does not stop the rest or the persistence',
      () async {
        final settings = _InMemorySettings();
        final compiled = <String>[];
        final warmup = VisualizerShaderWarmup.forTesting(settings);
        warmup.pauseBetweenShaders = Duration.zero;
        warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
          if (asset == kCompositeShaderAsset) {
            throw StateError('shader failed to compile');
          }
          compiled.add(asset);
        };
        await warmup.start(
          tier: VisualizerTier.t0,
          disabledScenePaths: const {},
          buildSignature: 'build-a',
        );
        final all = VisualizerShaderWarmup.shaderAssetsForTier(
          VisualizerTier.t0,
          const {},
        );
        expect(compiled, all.where((asset) => asset != kCompositeShaderAsset));
        expect(
          await settings.getValue<String>(kVisualizerShadersWarmedKey),
          'build-a:t0',
        );
      },
    );
  });
}
