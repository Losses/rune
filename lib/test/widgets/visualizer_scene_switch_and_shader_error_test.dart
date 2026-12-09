import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/visualizer_tier.dart';
import '../../widgets/visualizer/engine/scene_spec.dart';
import '../../widgets/visualizer/engine/scenes/scene_registry.dart';
import '../../widgets/visualizer/engine/shader_graph_renderer.dart';
import '../../widgets/visualizer/engine/tier_frame_pace.dart';
import '../../widgets/visualizer/visualizer_controller.dart';
import '../../widgets/visualizer/visualizer_surface.dart';

class _MemorySceneStore implements VisualizerSceneStore {
  @override
  Future<List<String>?> loadOrder() async => null;

  @override
  Future<List<String>?> loadDisabled() async => null;

  @override
  Future<void> save(List<String> order, List<String> disabled) async {}
}

/// Records the scenes the surface marks as initializing, which arms the
/// startup hang guard, instead of persisting them to settings.
class _RecordingScenesProvider extends VisualizerScenesProvider {
  _RecordingScenesProvider({
    required super.scenesChanged,
    required super.store,
    required super.sendScenes,
    required super.inputsChanged,
  }) : super.listening();

  final List<String> pendingScenes = [];

  @override
  void markScenePending(String path) => pendingScenes.add(path);

  @override
  void markSceneRendered(String path) {}
}

VisualizerFrameSignal _frame(
  String sceneName,
  int frameIndex, {
  int stateLen = 2848,
  bool isCoverWall = false,
}) {
  return VisualizerFrameSignal(
    sceneName: sceneName,
    time: 1.0 + frameIndex * (1 / 60),
    dt: 1 / 60,
    songTime: 1.0,
    seed: 1,
    songSeed: 1,
    frameIndex: frameIndex,
    firstFrame: frameIndex == 1,
    coversCount: 1,
    quality: 1.0,
    accentR: 0.0,
    accentG: 0.0,
    accentB: 0.0,
    hasAccent: false,
    energy: 0.5,
    bass: 0.5,
    mid: 0.5,
    treble: 0.5,
    beat: 0.0,
    phase: 0.0,
    bpm: 120.0,
    onset: 0.0,
    isCoverWall: isCoverWall,
    wantsCovers: false,
    musicFloats: List.filled(64, 0.0),
    inputs: List.filled(32, 0.0),
    params: List.filled(128, 0.0),
    shot: List.filled(16, 0.0),
    look: List.filled(8, 0.0),
    post: List.filled(24, 0.0),
    spectrum: List.filled(64, 0.0),
    waveform: List.filled(64, 0.0),
    state: List.filled(stateLen, 1.0),
    transitionKind: -1,
    transitionProgress: 0.0,
    transitionSeed: 1,
    transitionColor: const [0.0, 0.0, 0.0, 1.0],
    transitionCutin: const [0.0, 0.0, 0.0, 0.0],
    transitionExtra: const [0.0, 0.0, 0.0, 0.0],
    surfaceWidth: 0,
    surfaceHeight: 0,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test(
    'switching to a pre-warmed scene waits for its own state upload instead of '
    'drawing with the previous scene state texture and uniforms',
    () async {
      var ready = Completer<void>();
      final renderer = ShaderGraphRenderer(
        onFrameReady: (_) {
          if (!ready.isCompleted) ready.complete();
        },
        onPerfStats: (_) {},
        pace: TierFramePace(),
      );
      addTearDown(renderer.dispose);

      const tier = VisualizerTier.t2;
      final profile = TierProfile.forTier(tier);
      var frameTime = Duration.zero;

      // Preload and warm both scenes so neither is blocked on shader compile.
      await renderer.prepareScene(SceneRegistry.armillary, tier: tier);
      await renderer.prepareScene(SceneRegistry.toriiSea, tier: tier);

      Future<void> renderUntilDrawn(
        SceneSpec spec,
        VisualizerFrameSignal frame,
      ) async {
        ready = Completer<void>();
        for (var i = 0; i < 200 && !ready.isCompleted; i++) {
          await Future<void>.delayed(const Duration(milliseconds: 20));
          renderer.renderFrame(
            spec: spec,
            frame: frame,
            size: const ui.Size(64, 48),
            devicePixelRatio: 1.0,
            profile: profile,
            frameTime: frameTime += const Duration(milliseconds: 20),
          );
        }
        expect(ready.isCompleted, isTrue, reason: '${spec.id} never drew');
      }

      // Draw Armillary first and capture its uploaded state texture handle.
      await renderUntilDrawn(SceneRegistry.armillary, _frame('Armillary', 1));
      final armillaryStateImage = renderer.debugStatePacker.image!;
      expect(renderer.debugStatePacker.sceneId, SceneRegistry.armillary.id);

      // Now switch synchronously to Torii Sea before its state upload can land.
      final toriiBoundStateImages = <ui.Image>[];
      var syncReadbacksBeforeUpload = 0;
      renderer.debugOnSyncReadback = () {
        if (renderer.debugStatePacker.sceneId != SceneRegistry.toriiSea.id) {
          syncReadbacksBeforeUpload++;
        }
      };
      renderer.debugOnPassInputs = (passId, inputs) {
        if (inputs.isNotEmpty) {
          toriiBoundStateImages.add(inputs.first);
        }
      };

      final toriiFrame = _frame('Torii Sea', 2, stateLen: 512);
      ready = Completer<void>();
      // First renderFrame starts Torii Sea's async upload; it must NOT draw yet.
      renderer.renderFrame(
        spec: SceneRegistry.toriiSea,
        frame: toriiFrame,
        size: const ui.Size(64, 48),
        devicePixelRatio: 1.0,
        profile: profile,
        frameTime: frameTime += const Duration(milliseconds: 20),
      );
      expect(ready.isCompleted, isFalse);
      expect(syncReadbacksBeforeUpload, 0);
      expect(toriiBoundStateImages, isEmpty);

      // Once Torii Sea's upload lands, it draws using its own state image.
      await renderUntilDrawn(SceneRegistry.toriiSea, toriiFrame);
      expect(syncReadbacksBeforeUpload, 0);
      expect(renderer.debugStatePacker.sceneId, SceneRegistry.toriiSea.id);
      expect(toriiBoundStateImages, isNotEmpty);
      for (final bound in toriiBoundStateImages) {
        expect(
          identical(bound, armillaryStateImage),
          isFalse,
          reason: 'Torii Sea drew with Armillary state texture',
        );
      }
    },
  );

  test(
    'a failing shader load is attempted once without unhandled exceptions, '
    'combines with simultaneous engine errors, and clears on scene switch',
    () async {
      final controller = VisualizerController()..attach(resumesScene: true);
      final problems = VisualizerProblemCoordinator(controller);
      final loadCounts = <String, int>{};
      final reportedErrors = <(String, String)>[];

      const tier = VisualizerTier.t2;
      final profile = TierProfile.forTier(tier);
      final failingAsset = SceneRegistry.armillary.passes.first
          .shaderAssetForTier(tier);

      late final ShaderGraphRenderer renderer;
      renderer = ShaderGraphRenderer(
        onFrameReady: (_) {},
        onPerfStats: (_) {},
        onShaderError: (asset, message) {
          reportedErrors.add((asset, message));
          problems.handleShaderError(renderer);
        },
        pace: TierFramePace(),
      );
      addTearDown(renderer.dispose);

      renderer.debugLoadProgram = (assetPath) async {
        loadCounts[assetPath] = (loadCounts[assetPath] ?? 0) + 1;
        if (assetPath == failingAsset) {
          throw StateError('simulated corrupt shader asset');
        }
        return ui.FragmentProgram.fromAsset(assetPath);
      };

      // Surface marks Armillary active and prepares it; shader failure reports
      // through handleShaderError without throwing.
      problems.syncActiveScene(
        renderer,
        spec: SceneRegistry.armillary,
        tier: tier,
      );
      await renderer.prepareScene(SceneRegistry.armillary, tier: tier);
      expect(loadCounts[failingAsset], 1);
      expect(reportedErrors.length, 1);
      expect(reportedErrors.single.$1, failingAsset);
      expect(
        renderer.sceneError(SceneRegistry.armillary, tier: tier),
        contains(failingAsset),
      );
      expect(controller.problem.value, contains(failingAsset));
      expect(controller.waiting.value, isFalse);

      // Periodic status polls with no Rust engine error must not wipe the shader error.
      problems.setEngineError(null);
      expect(controller.problem.value, contains(failingAsset));

      // Simultaneous engine error and shader error are both surfaced rather
      // than hiding the shader failure behind the engine error.
      problems.setEngineError('audio device unavailable');
      expect(controller.problem.value, contains('audio device unavailable'));
      expect(controller.problem.value, contains(failingAsset));
      problems.setEngineError(null);
      expect(controller.problem.value, contains(failingAsset));
      expect(
        controller.problem.value,
        isNot(contains('audio device unavailable')),
      );

      // Repeated renderFrame ticks must not retry loading the failed shader.
      final frame = _frame('Armillary', 1);
      var frameTime = Duration.zero;
      for (var i = 0; i < 30; i++) {
        renderer.renderFrame(
          spec: SceneRegistry.armillary,
          frame: frame,
          size: const ui.Size(64, 48),
          devicePixelRatio: 1.0,
          profile: profile,
          frameTime: frameTime += const Duration(milliseconds: 16),
        );
      }
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(loadCounts[failingAsset], 1);
      expect(reportedErrors.length, 1);

      // Switching to a working scene through syncActiveScene clears controller.problem.
      await renderer.prepareScene(SceneRegistry.toriiSea, tier: tier);
      problems.syncActiveScene(
        renderer,
        spec: SceneRegistry.toriiSea,
        tier: tier,
      );
      expect(controller.problem.value, isNull);

      // Switching back to the failed scene restores its recorded error without retrying.
      problems.syncActiveScene(
        renderer,
        spec: SceneRegistry.armillary,
        tier: tier,
      );
      expect(controller.problem.value, contains(failingAsset));
      expect(loadCounts[failingAsset], 1);
    },
  );

  test(
    'a late default-scene shader error after switching to Cover Wall stays cleared',
    () async {
      final controller = VisualizerController()..attach();
      final problems = VisualizerProblemCoordinator(controller);
      const tier = VisualizerTier.t2;
      final failingAsset = SceneRegistry.defaultScene.passes.first
          .shaderAssetForTier(tier);
      final gate = Completer<void>();

      late final ShaderGraphRenderer renderer;
      renderer = ShaderGraphRenderer(
        onFrameReady: (_) {},
        onPerfStats: (_) {},
        onShaderError: (_, _) => problems.handleShaderError(renderer),
        pace: TierFramePace(),
      );
      addTearDown(renderer.dispose);

      renderer.debugLoadProgram = (assetPath) async {
        if (assetPath == failingAsset) {
          await gate.future;
          throw StateError('late shader load failure');
        }
        return ui.FragmentProgram.fromAsset(assetPath);
      };

      problems.syncActiveScene(
        renderer,
        spec: SceneRegistry.defaultScene,
        tier: tier,
      );
      final pendingPrepare = renderer.prepareScene(
        SceneRegistry.defaultScene,
        tier: tier,
      );

      // Switch to Cover Wall (no active scene) before the shader failure arrives.
      problems.syncActiveScene(renderer, spec: null, tier: tier);
      expect(controller.problem.value, isNull);

      gate.complete();
      await pendingPrepare;

      // The late onShaderError callback must not fall back to defaultScene and
      // republish a stale error while Cover Wall is showing.
      expect(
        renderer.sceneError(SceneRegistry.defaultScene, tier: tier),
        contains(failingAsset),
      );
      expect(controller.problem.value, isNull);
    },
  );

  test(
    'a stalled shader load times out, reports an error, and does not retry',
    () async {
      final controller = VisualizerController()..attach(resumesScene: true);
      final problems = VisualizerProblemCoordinator(controller);
      const tier = VisualizerTier.t2;
      final profile = TierProfile.forTier(tier);
      final stalledAsset = SceneRegistry.armillary.passes.first
          .shaderAssetForTier(tier);
      var attempts = 0;

      late final ShaderGraphRenderer renderer;
      renderer = ShaderGraphRenderer(
        onFrameReady: (_) {},
        onPerfStats: (_) {},
        onShaderError: (_, _) => problems.handleShaderError(renderer),
        shaderLoadTimeout: const Duration(milliseconds: 50),
        pace: TierFramePace(),
      );
      addTearDown(renderer.dispose);

      renderer.debugLoadProgram = (assetPath) {
        if (assetPath == stalledAsset) {
          attempts++;
          return Completer<ui.FragmentProgram>().future;
        }
        return ui.FragmentProgram.fromAsset(assetPath);
      };

      problems.syncActiveScene(
        renderer,
        spec: SceneRegistry.armillary,
        tier: tier,
      );
      await renderer
          .prepareScene(SceneRegistry.armillary, tier: tier)
          .timeout(const Duration(seconds: 2));

      expect(attempts, 1);
      expect(
        renderer.sceneError(SceneRegistry.armillary, tier: tier),
        contains(stalledAsset),
      );
      expect(controller.problem.value, contains(stalledAsset));
      expect(controller.waiting.value, isFalse);

      // Subsequent ticks do not re-attempt the timed-out shader.
      final frame = _frame('Armillary', 1);
      renderer.renderFrame(
        spec: SceneRegistry.armillary,
        frame: frame,
        size: const ui.Size(64, 48),
        devicePixelRatio: 1.0,
        profile: profile,
        frameTime: const Duration(milliseconds: 16),
      );
      await Future<void>.delayed(const Duration(milliseconds: 80));
      expect(attempts, 1);
    },
  );

  testWidgets(
    'VisualizerSurface reports shader load failures and clears them on '
    'working scene switches and Cover Wall',
    (tester) async {
      final controller = VisualizerController();
      final frames = StreamController<RustSignalPack<VisualizerFrameSignal>>();
      final scenesStream = StreamController<VisualizerScenesChanged>();
      final inputsStream = StreamController<VisualizerInputsChanged>();
      final scenesProvider = VisualizerScenesProvider.listening(
        scenesChanged: scenesStream.stream,
        store: _MemorySceneStore(),
        sendScenes: (_) {},
        inputsChanged: inputsStream.stream,
      );
      final tierProvider = VisualizerTierProvider(autoLoad: false);
      final tier = tierProvider.effectiveTier;
      final failingAsset = SceneRegistry.armillary.passes.first
          .shaderAssetForTier(tier);
      final loadCounts = <String, int>{};

      addTearDown(() async {
        // Pump an empty widget first so VisualizerSurface disposes cleanly
        // before providers and stream controllers tear down.
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        scenesProvider.dispose();
        tierProvider.dispose();
        unawaited(frames.close());
        unawaited(scenesStream.close());
        unawaited(inputsStream.close());
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenesProvider,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(
              value: tierProvider,
            ),
          ],
          child: FluentApp(
            home: SizedBox(
              width: 320,
              height: 180,
              child: VisualizerSurface(
                controller: controller,
                debugFrameStream: frames.stream,
                debugVisibilityCoordinator:
                    VisualizerVisibilityCoordinator.forTesting(
                      onVisibleChanged: (_) {},
                    ),
                debugSendSignal: (_) {},
                debugLoadProgram: (assetPath) async {
                  loadCounts[assetPath] = (loadCounts[assetPath] ?? 0) + 1;
                  if (assetPath == failingAsset) {
                    throw StateError('simulated surface shader failure');
                  }
                  return ui.FragmentProgram.fromAsset(assetPath);
                },
              ),
            ),
          ),
        ),
      );

      // Post-frame _start() prepares Armillary and fails once without throwing.
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(loadCounts[failingAsset], 1);
      expect(controller.problem.value, contains(failingAsset));

      // Ticking frames on Armillary does not retry loading the failed shader.
      frames.add(RustSignalPack(_frame('Armillary', 1), Uint8List(0)));
      for (var i = 0; i < 5; i++) {
        await tester.pump(const Duration(milliseconds: 20));
      }
      expect(loadCounts[failingAsset], 1);
      expect(controller.problem.value, contains(failingAsset));

      // Switching to a working scene through VisualizerSurface's frame stream
      // clears controller.problem automatically.
      frames.add(
        RustSignalPack(_frame('Torii Sea', 2, stateLen: 512), Uint8List(0)),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(controller.problem.value, isNull);

      // Switching back to Armillary republishes its recorded error without retrying.
      frames.add(RustSignalPack(_frame('Armillary', 3), Uint8List(0)));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));
      expect(controller.problem.value, contains(failingAsset));
      expect(loadCounts[failingAsset], 1);

      // Switching to Cover Wall clears controller.problem cleanly.
      frames.add(
        RustSignalPack(
          _frame('Cover Wall', 4, isCoverWall: true),
          Uint8List(0),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));
      expect(controller.problem.value, isNull);
    },
  );

  testWidgets(
    'VisualizerSurface keeps controller.problem clear when default-scene '
    'shader fails after switching to Cover Wall',
    (tester) async {
      final controller = VisualizerController();
      final frames = StreamController<RustSignalPack<VisualizerFrameSignal>>();
      final scenesStream = StreamController<VisualizerScenesChanged>();
      final inputsStream = StreamController<VisualizerInputsChanged>();
      final scenesProvider = VisualizerScenesProvider.listening(
        scenesChanged: scenesStream.stream,
        store: _MemorySceneStore(),
        sendScenes: (_) {},
        inputsChanged: inputsStream.stream,
      );
      final tierProvider = VisualizerTierProvider(autoLoad: false);
      final tier = tierProvider.effectiveTier;
      final failingAsset = SceneRegistry.defaultScene.passes.first
          .shaderAssetForTier(tier);
      final loadGate = Completer<void>();

      addTearDown(() async {
        if (!loadGate.isCompleted) loadGate.complete();
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        scenesProvider.dispose();
        tierProvider.dispose();
        unawaited(frames.close());
        unawaited(scenesStream.close());
        unawaited(inputsStream.close());
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenesProvider,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(
              value: tierProvider,
            ),
          ],
          child: FluentApp(
            home: SizedBox(
              width: 320,
              height: 180,
              child: VisualizerSurface(
                controller: controller,
                debugFrameStream: frames.stream,
                debugVisibilityCoordinator:
                    VisualizerVisibilityCoordinator.forTesting(
                      onVisibleChanged: (_) {},
                    ),
                debugSendSignal: (_) {},
                debugLoadProgram: (assetPath) async {
                  if (assetPath == failingAsset) {
                    await loadGate.future;
                    throw StateError('late default-scene failure');
                  }
                  return ui.FragmentProgram.fromAsset(assetPath);
                },
              ),
            ),
          ),
        ),
      );

      // Start preparing defaultScene, then switch to Cover Wall before it fails.
      await tester.pump();
      frames.add(
        RustSignalPack(
          _frame('Cover Wall', 1, isCoverWall: true),
          Uint8List(0),
        ),
      );
      await tester.pump();
      expect(controller.problem.value, isNull);

      // Complete the late default-scene failure; Cover Wall must remain clear.
      loadGate.complete();
      await tester.pump(const Duration(milliseconds: 50));
      expect(controller.problem.value, isNull);
    },
  );

  testWidgets(
    'VisualizerSurface marks the default scene pending when its first frame '
    'arrives, so the startup hang guard covers it',
    (tester) async {
      final controller = VisualizerController();
      final frames = StreamController<RustSignalPack<VisualizerFrameSignal>>();
      final scenesStream = StreamController<VisualizerScenesChanged>();
      final inputsStream = StreamController<VisualizerInputsChanged>();
      final scenesProvider = _RecordingScenesProvider(
        scenesChanged: scenesStream.stream,
        store: _MemorySceneStore(),
        sendScenes: (_) {},
        inputsChanged: inputsStream.stream,
      );
      final tierProvider = VisualizerTierProvider(autoLoad: false);

      addTearDown(() async {
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        scenesProvider.dispose();
        tierProvider.dispose();
        unawaited(frames.close());
        unawaited(scenesStream.close());
        unawaited(inputsStream.close());
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenesProvider,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(
              value: tierProvider,
            ),
          ],
          child: FluentApp(
            home: SizedBox(
              width: 320,
              height: 180,
              child: VisualizerSurface(
                controller: controller,
                debugFrameStream: frames.stream,
                debugVisibilityCoordinator:
                    VisualizerVisibilityCoordinator.forTesting(
                      onVisibleChanged: (_) {},
                    ),
                debugSendSignal: (_) {},
              ),
            ),
          ),
        ),
      );

      // Post-frame _start() prepares the default scene before any frame.
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(scenesProvider.pendingScenes, isEmpty);

      final defaultScene = SceneRegistry.defaultScene;
      frames.add(
        RustSignalPack(_frame(defaultScene.displayName, 1), Uint8List(0)),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));
      expect(scenesProvider.pendingScenes, [
        'builtin:${defaultScene.displayName}',
      ]);
    },
  );
}
