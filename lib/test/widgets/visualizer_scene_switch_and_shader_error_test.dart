import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scene_spec.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';
import 'package:rune/widgets/visualizer/visualizer_controller.dart';
import 'package:rune/widgets/visualizer/visualizer_surface.dart';

VisualizerFrameSignal _frame(
  String sceneName,
  int frameIndex, {
  int stateLen = 2848,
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
    isCoverWall: false,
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
    'a failing shader load is attempted once without unhandled exceptions and '
    'reports controller.problem until switching to a working scene',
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
          problems.setShaderError(
            renderer.sceneError(SceneRegistry.armillary, tier: tier),
          );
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

      // Initial preparation fails on Armillary's shader cleanly without throwing.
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

      // Switching to a working scene clears controller.problem.
      await renderer.prepareScene(SceneRegistry.toriiSea, tier: tier);
      expect(renderer.sceneError(SceneRegistry.toriiSea, tier: tier), isNull);
      problems.setShaderError(
        renderer.sceneError(SceneRegistry.toriiSea, tier: tier),
      );
      expect(controller.problem.value, isNull);
    },
  );
}
