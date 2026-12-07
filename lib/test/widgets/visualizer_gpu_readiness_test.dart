import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

VisualizerFrameSignal _frame(String sceneName, int frameIndex) {
  return VisualizerFrameSignal(
    sceneName: sceneName,
    time: 1.0,
    dt: 1 / 60,
    songTime: 1.0,
    seed: 1,
    songSeed: 1,
    frameIndex: frameIndex,
    firstFrame: false,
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
    wantsCovers: true,
    musicFloats: List.filled(64, 0.0),
    inputs: List.filled(32, 0.0),
    params: List.filled(128, 0.0),
    shot: List.filled(16, 0.0),
    look: List.filled(8, 0.0),
    post: List.filled(24, 0.0),
    spectrum: List.filled(64, 0.0),
    waveform: List.filled(64, 0.0),
    state: List.filled(2848, 0.0),
    transitionKind: 0,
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

  // Opening CRT Wall or Paperclip on ANGLE/D3D11 froze the app: the renderer
  // ran the scene's passes through toImageSync while the driver was still
  // compiling their pipelines, and the synchronous readback held the UI
  // thread for the whole compile. While a scene's pipelines compile, the
  // ticker must keep ticking without a synchronous readback, the picture
  // already on screen must stay paintable, and the scene must draw once the
  // compile finishes.
  test(
    'a scene still compiling on the GPU never reaches the synchronous '
    'readback, and draws once compiled',
    () async {
      var ready = Completer<void>();
      final renderer = ShaderGraphRenderer(
        onFrameReady: (_) {
          if (!ready.isCompleted) ready.complete();
        },
        onPerfStats: (_) {},
        pace: TierFramePace(),
      );
      const tier = VisualizerTier.t2;
      final profile = TierProfile.forTier(tier);
      var frameTime = Duration.zero;

      Future<void> renderUntilDrawn(VisualizerFrameSignal frame) async {
        final spec = SceneRegistry.byName(frame.sceneName);
        ready = Completer<void>();
        for (var i = 0; i < 200 && !ready.isCompleted; i++) {
          await Future<void>.delayed(const Duration(milliseconds: 40));
          renderer.renderFrame(
            spec: spec,
            frame: frame,
            size: const ui.Size(64, 48),
            devicePixelRatio: 1.0,
            profile: profile,
            frameTime: frameTime += const Duration(milliseconds: 40),
          );
        }
        expect(ready.isCompleted, isTrue, reason: 'the frame was never drawn');
      }

      void paint() {
        final recorder = ui.PictureRecorder();
        renderer.paintComposite(ui.Canvas(recorder), const ui.Size(64, 48));
        recorder.endRecording().dispose();
      }

      // A fast scene fully drawn first, as the picture on screen when the
      // user opens the slow one.
      await renderer.prepareScene(SceneRegistry.armillary, tier: tier);
      await renderUntilDrawn(_frame('Armillary', 1));
      paint();

      // Hold CRT Wall's GPU compiles, as FXC holds them for minutes on a
      // cold cache, while every other program compiles at once.
      final crtAssets = {
        for (final pass in SceneRegistry.crtWall.passes)
          pass.shaderAssetForTier(tier),
      };
      final compileGate = Completer<void>();
      renderer.debugGpuCompileDelay = (asset) =>
          crtAssets.contains(asset) ? compileGate.future : Future.value();
      var syncReadbacks = 0;
      renderer.debugOnSyncReadback = () => syncReadbacks++;

      unawaited(renderer.prepareScene(SceneRegistry.crtWall, tier: tier));
      final crtFrame = _frame('CRT Wall', 2);
      for (var i = 0; i < 100; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 20));
        renderer.renderFrame(
          spec: SceneRegistry.crtWall,
          frame: crtFrame,
          size: const ui.Size(64, 48),
          devicePixelRatio: 1.0,
          profile: profile,
          frameTime: frameTime += const Duration(milliseconds: 20),
        );
      }
      expect(
        syncReadbacks,
        0,
        reason:
            'a pass ran through toImageSync while its GPU pipeline was '
            'still compiling; that readback blocks the UI thread',
      );
      // The picture already on screen stays paintable while the new scene
      // compiles.
      paint();

      compileGate.complete();
      await renderUntilDrawn(crtFrame);
      expect(syncReadbacks, greaterThan(0));
      paint();

      renderer.dispose();
    },
    timeout: const Timeout(Duration(minutes: 5)),
  );
}