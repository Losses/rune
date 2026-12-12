import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

import 'package:rune/constants/configurations.dart';
import 'package:rune/providers/visualizer_scenes.dart';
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

/// The persisted per-shader progress: the signature and the warmed assets.
Future<(String?, Set<String>)> _persistedProgress(
  _InMemorySettings settings,
) async {
  final stored = await settings.getValue<String>(kVisualizerShadersWarmedKey);
  if (stored == null) return (null, <String>{});
  final map = jsonDecode(stored) as Map<String, Object?>;
  return (
    map['signature'] as String,
    (map['assets'] as List).cast<String>().toSet(),
  );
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

    test('the slowest FXC shaders compile after every fast scene', () {
      final assets = VisualizerShaderWarmup.shaderAssetsForTier(
        VisualizerTier.t3,
        const {},
      );
      final slowAssets = <String>{
        for (final spec in [
          SceneRegistry.crtWall,
          SceneRegistry.neonStreet,
          SceneRegistry.paperclip,
        ])
          for (final pass in spec.passes)
            pass.shaderAssetForTier(VisualizerTier.t3),
      };
      // Every CRT Wall, Neon Street, and Paperclip pass sits at the tail of the list.
      expect(
        assets.sublist(assets.length - slowAssets.length).toSet(),
        slowAssets,
      );
      const crtWallView = 'lib/shaders/visualizer/crt_wall_view.frag';
      const neonStreetGrade = 'lib/shaders/visualizer/neon_street_grade.frag';
      const paperclipView = 'lib/shaders/visualizer/paperclip_view.frag';
      const fastAssets = [
        kCompositeShaderAsset,
        kBloomShaderAsset,
        kBloomUpShaderAsset,
        'lib/shaders/visualizer/armillary.frag',
        'lib/shaders/visualizer/emoji_tunnel.frag',
        'lib/shaders/visualizer/torii_sea.frag',
        'lib/shaders/visualizer/growth_view.frag',
      ];
      for (final fast in fastAssets) {
        expect(
          assets.indexOf(fast),
          lessThan(assets.indexOf(crtWallView)),
          reason: fast,
        );
        expect(
          assets.indexOf(fast),
          lessThan(assets.indexOf(neonStreetGrade)),
          reason: fast,
        );
        expect(
          assets.indexOf(fast),
          lessThan(assets.indexOf(paperclipView)),
          reason: fast,
        );
      }
    });
  });

  group('start and cancel', () {
    test('cancel keeps the compiled shaders persisted and the next start '
        'compiles only the remaining ones', () async {
      final settings = _InMemorySettings();
      final compiled = <String>[];
      final warmup = VisualizerShaderWarmup.forTesting(settings);
      warmup.pauseBetweenShaders = Duration.zero;
      var cancelOnce = true;
      warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
        compiled.add(asset);
        if (cancelOnce) {
          cancelOnce = false;
          // The scan ended while the first shader compiled.
          warmup.cancel();
        }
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
      expect(compiled, [all.first]);
      final (signature, warmed) = await _persistedProgress(settings);
      expect(signature, 'build-a:t3');
      expect(warmed, {all.first});

      // A fresh instance resumes from the persisted progress, as after an
      // app restart.
      compiled.clear();
      final resumed = recordingWarmup(settings, compiled);
      await resumed.start(
        tier: VisualizerTier.t3,
        disabledScenePaths: const {},
        buildSignature: 'build-a',
      );
      expect(compiled, all.skip(1));
      final (resumeSignature, resumeWarmed) = await _persistedProgress(
        settings,
      );
      expect(resumeSignature, 'build-a:t3');
      expect(resumeWarmed, all.toSet());
    });

    test('each shader is persisted as soon as it compiles', () async {
      final settings = _InMemorySettings();
      final compiled = <String>[];
      final warmup = VisualizerShaderWarmup.forTesting(settings);
      warmup.pauseBetweenShaders = Duration.zero;
      warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
        // Everything compiled before this shader is already on disk.
        final (signature, warmed) = await _persistedProgress(settings);
        if (compiled.isNotEmpty) {
          expect(signature, 'build-a:t3');
          expect(warmed, compiled.toSet());
        }
        compiled.add(asset);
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
      expect(compiled, all);
    });

    test(
      'finishing all shaders persists them; a second start is a no-op',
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
        final (signature, warmed) = await _persistedProgress(settings);
        expect(signature, 'build-a:t3');
        expect(warmed, all.toSet());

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
      'changing the tier or the build signature resets the progress',
      () async {
        final settings = _InMemorySettings();
        final compiled = <String>[];
        final warmup = recordingWarmup(settings, compiled);
        await warmup.start(
          tier: VisualizerTier.t3,
          disabledScenePaths: const {},
          buildSignature: 'build-a',
        );

        compiled.clear();
        await warmup.start(
          tier: VisualizerTier.t2,
          disabledScenePaths: const {},
          buildSignature: 'build-a',
        );
        final t2Assets = VisualizerShaderWarmup.shaderAssetsForTier(
          VisualizerTier.t2,
          const {},
        );
        // The whole T2 set compiles again, not just the T3/T2 difference.
        expect(compiled, t2Assets);
        final (t2Signature, t2Warmed) = await _persistedProgress(settings);
        expect(t2Signature, 'build-a:t2');
        expect(t2Warmed, t2Assets.toSet());

        compiled.clear();
        await warmup.start(
          tier: VisualizerTier.t2,
          disabledScenePaths: const {},
          buildSignature: 'build-b',
        );
        expect(compiled, t2Assets);
        final (bSignature, bWarmed) = await _persistedProgress(settings);
        expect(bSignature, 'build-b:t2');
        expect(bWarmed, t2Assets.toSet());
      },
    );

    test('one failing shader does not stop the rest; the next start retries '
        'only that shader', () async {
      final settings = _InMemorySettings();
      final compiled = <String>[];
      final attempted = <String>[];
      final warmup = VisualizerShaderWarmup.forTesting(settings);
      warmup.pauseBetweenShaders = Duration.zero;
      warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
        attempted.add(asset);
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
      final (signature, warmed) = await _persistedProgress(settings);
      expect(signature, 'build-a:t0');
      expect(warmed, all.where((a) => a != kCompositeShaderAsset).toSet());

      attempted.clear();
      await warmup.start(
        tier: VisualizerTier.t0,
        disabledScenePaths: const {},
        buildSignature: 'build-a',
      );
      expect(attempted, [kCompositeShaderAsset]);
    });
  });

  group('legacy persisted value', () {
    test('a plain signature string still skips a completed warmup', () async {
      final settings = _InMemorySettings();
      await settings.setValue<String>(
        kVisualizerShadersWarmedKey,
        'build-a:t3',
      );
      final compiled = <String>[];
      final warmup = recordingWarmup(settings, compiled);
      await warmup.start(
        tier: VisualizerTier.t3,
        disabledScenePaths: const {},
        buildSignature: 'build-a',
      );
      expect(compiled, isEmpty);
    });

    test(
      'a plain signature string of another build warms everything again',
      () async {
        final settings = _InMemorySettings();
        await settings.setValue<String>(
          kVisualizerShadersWarmedKey,
          'old-build:t3',
        );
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
        final (signature, warmed) = await _persistedProgress(settings);
        expect(signature, 'build-a:t3');
        expect(warmed, all.toSet());
      },
    );

    test('a malformed stored value warms everything again', () async {
      final settings = _InMemorySettings();
      await settings.setValue<String>(
        kVisualizerShadersWarmedKey,
        '{"signature": 42}',
      );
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
    });
  });

  group('the last used scene', () {
    // The Windows record of a real short scan: five shaders compiled, then
    // the scan ended and cancelled the run. With the slow scenes last, the
    // CRT Wall the user resumes was never warmed and its first full-size
    // frame paid the whole FXC compile on the UI thread.
    test('a scan cancelled after a few shaders still warms the scene the '
        'user resumes', () async {
      final settings = _InMemorySettings();
      await settings.setValue<String>(
        kVisualizerLastSceneKey,
        'builtin:CRT Wall',
      );
      final compiled = <String>[];
      final warmup = VisualizerShaderWarmup.forTesting(settings);
      warmup.pauseBetweenShaders = Duration.zero;
      warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
        compiled.add(asset);
        if (compiled.length == 5) warmup.cancel();
      };
      await warmup.start(
        tier: VisualizerTier.t2,
        disabledScenePaths: const {},
        buildSignature: 'build-a',
      );
      final crtAssets = [
        for (final pass in SceneRegistry.crtWall.passes)
          pass.shaderAssetForTier(VisualizerTier.t2),
      ];
      expect(compiled, containsAll(crtAssets));
    });

    test('the last scene compiles before the other scenes, slow ones still '
        'last without one', () {
      const crtWallView = 'lib/shaders/visualizer/crt_wall_view.frag';
      const paperclipView = 'lib/shaders/visualizer/paperclip_view.frag';
      final prioritized = VisualizerShaderWarmup.shaderAssetsForTier(
        VisualizerTier.t3,
        const {},
        lastScenePath: 'builtin:Paperclip',
      );
      final plain = VisualizerShaderWarmup.shaderAssetsForTier(
        VisualizerTier.t3,
        const {},
      );
      expect(prioritized.toSet(), plain.toSet());
      expect(
        prioritized.indexOf(paperclipView),
        lessThan(prioritized.indexOf('lib/shaders/visualizer/armillary.frag')),
      );
      expect(
        prioritized.indexOf(crtWallView),
        greaterThan(
          prioritized.indexOf('lib/shaders/visualizer/torii_sea.frag'),
        ),
      );
    });

    test('a cover wall, custom or disabled last scene leaves the order '
        'alone', () {
      for (final path in [
        kCoverWallScenePath,
        '/music/scenes/custom.rns',
        'builtin:CRT Wall',
      ]) {
        final disabled = path == 'builtin:CRT Wall'
            ? const {'builtin:CRT Wall'}
            : const <String>{};
        expect(
          VisualizerShaderWarmup.shaderAssetsForTier(
            VisualizerTier.t3,
            disabled,
            lastScenePath: path,
          ),
          VisualizerShaderWarmup.shaderAssetsForTier(
            VisualizerTier.t3,
            disabled,
          ),
        );
      }
    });
  });

  group('isolated FileShaderWarmupStateStore', () {
    test(
      'persists to shader_warmup_state.json without touching SettingsManager and supports fresh cross-instance reads',
      () async {
        final tempDir = await Directory.systemTemp.createTemp(
          'rune_warmup_state_test_',
        );
        addTearDown(() async {
          if (await tempDir.exists()) {
            await tempDir.delete(recursive: true);
          }
        });

        final settings = _InMemorySettings();
        final writerStore = FileShaderWarmupStateStore(
          directoryPathProvider: () async => tempDir.path,
        );
        final readerStore = FileShaderWarmupStateStore(
          directoryPathProvider: () async => tempDir.path,
        );

        expect(
          await VisualizerShaderWarmup.isWarmedFor(
            tier: VisualizerTier.t0,
            disabledScenePaths: const {},
            buildSignature: 'build-disk',
            settings: settings,
            stateStore: readerStore,
          ),
          isFalse,
        );

        final compiled = <String>[];
        final warmup = VisualizerShaderWarmup.forTesting(
          settings,
          stateStore: writerStore,
        );
        warmup.pauseBetweenShaders = Duration.zero;
        warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
          compiled.add(asset);
        };

        await warmup.start(
          tier: VisualizerTier.t0,
          disabledScenePaths: const {},
          buildSignature: 'build-disk',
        );

        expect(compiled, isNotEmpty);
        // SettingsManager (rune.gs) must never be written to for warmup state.
        expect(
          await settings.getValue<String>(kVisualizerShadersWarmedKey),
          isNull,
        );
        final stateFile = File(
          '${tempDir.path}${Platform.pathSeparator}$kShaderWarmupStateFileName',
        );
        expect(await stateFile.exists(), isTrue);

        // A completely separate reader instance immediately observes fresh
        // disk state without any in-memory sharing.
        expect(
          await VisualizerShaderWarmup.isWarmedFor(
            tier: VisualizerTier.t0,
            disabledScenePaths: const {},
            buildSignature: 'build-disk',
            settings: settings,
            stateStore: readerStore,
          ),
          isTrue,
        );

        final secondCompiled = <String>[];
        final secondWarmup = VisualizerShaderWarmup.forTesting(
          settings,
          stateStore: readerStore,
        );
        secondWarmup.pauseBetweenShaders = Duration.zero;
        secondWarmup.compileAssetOverride =
            (asset, samplerCount, fallback) async {
              secondCompiled.add(asset);
            };
        await secondWarmup.start(
          tier: VisualizerTier.t0,
          disabledScenePaths: const {},
          buildSignature: 'build-disk',
        );
        expect(secondCompiled, isEmpty);
      },
    );

    test(
      'targeted worker mode compiles only listed assets in order and never writes state file',
      () async {
        final tempDir = await Directory.systemTemp.createTemp(
          'rune_warmup_worker_test_',
        );
        addTearDown(() async {
          if (await tempDir.exists()) {
            await tempDir.delete(recursive: true);
          }
        });

        final settings = _InMemorySettings();
        final store = FileShaderWarmupStateStore(
          directoryPathProvider: () async => tempDir.path,
        );
        final compiled = <String>[];
        final progressEvents = <(int, int, String)>[];

        final warmup = VisualizerShaderWarmup.forTesting(
          settings,
          stateStore: store,
        );
        warmup.pauseBetweenShaders = Duration.zero;
        warmup.compileAssetOverride = (asset, samplerCount, fallback) async {
          compiled.add(asset);
        };

        final targetAssets = <String>[
          'lib/shaders/visualizer/armillary.frag',
          'lib/shaders/visualizer/torii_sea.frag',
        ];
        await warmup.start(
          tier: VisualizerTier.t2,
          disabledScenePaths: const {},
          buildSignature: 'build-worker',
          assets: targetAssets,
          onProgress: (completed, total, asset) {
            progressEvents.add((completed, total, asset));
          },
        );

        expect(compiled, targetAssets);
        expect(progressEvents, [
          (1, 2, 'lib/shaders/visualizer/armillary.frag'),
          (2, 2, 'lib/shaders/visualizer/torii_sea.frag'),
        ]);
        final stateFile = File(
          '${tempDir.path}${Platform.pathSeparator}$kShaderWarmupStateFileName',
        );
        expect(await stateFile.exists(), isFalse);
      },
    );

    test(
      'markAssetsWarmed merges persisted assets and areAssetsWarmedFor checks subsets',
      () async {
        final tempDir = await Directory.systemTemp.createTemp(
          'rune_warmup_mark_test_',
        );
        addTearDown(() async {
          if (await tempDir.exists()) {
            await tempDir.delete(recursive: true);
          }
        });

        final store = FileShaderWarmupStateStore(
          directoryPathProvider: () async => tempDir.path,
        );
        final requiredArmillary = VisualizerShaderWarmup.requiredAssetsForScene(
          SceneRegistry.armillary,
          tier: VisualizerTier.t2,
        );
        expect(requiredArmillary, contains(kCompositeShaderAsset));
        expect(
          requiredArmillary,
          contains(
            SceneRegistry.armillary.passes.first.shaderAssetForTier(
              VisualizerTier.t2,
            ),
          ),
        );

        expect(
          await VisualizerShaderWarmup.areAssetsWarmedFor(
            assets: requiredArmillary,
            tier: VisualizerTier.t2,
            buildSignature: 'build-mark',
            stateStore: store,
          ),
          isFalse,
        );

        await Future.wait([
          for (final asset in requiredArmillary)
            VisualizerShaderWarmup.markAssetsWarmed(
              tier: VisualizerTier.t2,
              buildSignature: 'build-mark',
              assets: [asset],
              stateStore: store,
            ),
        ]);

        expect(
          await VisualizerShaderWarmup.areAssetsWarmedFor(
            assets: requiredArmillary,
            tier: VisualizerTier.t2,
            buildSignature: 'build-mark',
            stateStore: store,
          ),
          isTrue,
        );
      },
    );
  });
}
