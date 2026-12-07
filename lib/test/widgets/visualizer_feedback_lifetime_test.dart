import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scene_spec.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

VisualizerFrameSignal _frame(String scene, double time) =>
    VisualizerFrameSignal(
      sceneName: scene,
      time: time,
      dt: 1 / 60,
      songTime: time,
      seed: 1,
      songSeed: 1,
      frameIndex: (time * 60).round(),
      firstFrame: false,
      coversCount: 0,
      quality: 1.0,
      accentR: 0.8,
      accentG: 0.3,
      accentB: 0.2,
      hasAccent: true,
      energy: 0.5,
      bass: 0.5,
      mid: 0.5,
      treble: 0.5,
      beat: 0.3,
      phase: 0.2,
      bpm: 120.0,
      onset: 0.0,
      isCoverWall: false,
      wantsCovers: false,
      musicFloats: List.filled(64, 0.3),
      inputs: List.filled(32, 0.3),
      params: List.filled(128, 0.5),
      shot: List.filled(16, 0.5),
      look: List.filled(8, 0.5),
      post: List.filled(24, 0.5),
      spectrum: List.filled(64, 0.4),
      waveform: List.filled(64, 0.1),
      state: List.filled(2848, 0.25),
      transitionKind: -1,
      transitionProgress: 0.0,
      transitionSeed: 0,
      transitionColor: const [0.0, 0.0, 0.0, 1.0],
      transitionCutin: const [0.0, 0.0, 0.0, 0.0],
      transitionExtra: const [0.0, 0.0, 0.0, 0.0],
      surfaceWidth: 0,
      surfaceHeight: 0,
    );

/// Draws [frames] frames of [spec] on [tier] and returns, for each pass that
/// read an image a pass drew on an earlier frame, the pass, the frame and
/// the frame the image came from; and how often a persistent pass read a
/// last frame (an image of more than one pixel where it reads its last
/// frame; the fallback has one).
Future<(List<String>, int)> _run(
  SceneSpec spec,
  VisualizerTier tier, {
  int frames = 10,
}) async {
  var drawn = 0;
  var ready = Completer<void>();
  final renderer = ShaderGraphRenderer(
    onFrameReady: (_) {
      drawn++;
      if (!ready.isCompleted) ready.complete();
    },
    onPerfStats: (_) {},
    pace: TierFramePace(),
  );
  addTearDown(renderer.dispose);
  final madeOn = <ui.Image, int>{};
  final reads = <String>[];
  var lastFrameReads = 0;
  // Where each persistent pass reads its last frame, among its inputs.
  final prevSlot = {
    for (final p in spec.passes)
      if (p.persistent) p.id: p.inputs.indexWhere((i) => i is PassInputPrev),
  };
  renderer.debugOnPassImage = (image) => madeOn[image] = drawn;
  renderer.debugOnPassInputs = (passId, inputs) {
    for (final image in inputs) {
      final made = madeOn[image];
      if (made != null && made < drawn) {
        reads.add('$passId on frame $drawn read an image of frame $made');
      }
    }
    final slot = prevSlot[passId];
    if (slot != null && slot >= 0 && inputs[slot].width > 1) {
      lastFrameReads++;
    }
  };

  await renderer.prepareScene(spec, tier: tier);
  var frameTime = Duration.zero;
  while (drawn < frames) {
    ready = Completer<void>();
    for (var i = 0; i < 200 && !ready.isCompleted; i++) {
      await Future<void>.delayed(const Duration(milliseconds: 20));
      renderer.renderFrame(
        spec: spec,
        frame: _frame(spec.displayName, 1.0 + drawn / 20),
        size: const ui.Size(128, 96),
        devicePixelRatio: 1.0,
        profile: TierProfile.forTier(tier),
        frameTime: frameTime += const Duration(milliseconds: 60),
      );
    }
    expect(ready.isCompleted, isTrue, reason: '${spec.id} never drew');
  }
  return (reads, lastFrameReads);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // An image from toImageSync keeps the drawing it came from, inputs and
  // all, for as long as it lives. A pass that read an image a pass drew on an
  // earlier frame kept that frame's drawing, and so, through its own last
  // image, every frame before: Neon Street's trail on T3 held 730 MB of GPU
  // memory more each second until the memory ran out (AMD Radeon 780M).
  // Persistent passes read a copy from Picture.toImage, which holds nothing.
  for (final tier in [VisualizerTier.t1, VisualizerTier.t3]) {
    for (final spec in SceneRegistry.all) {
      test(
        '${spec.displayName} on $tier reads no image of an earlier frame',
        () async {
          final (reads, lastFrameReads) = await _run(spec, tier);
          expect(reads, isEmpty);
          if (spec.passes.any((p) => p.persistent && p.minTier.number <= 1)) {
            // The copies arrive: a persistent pass reads its last frame.
            expect(lastFrameReads, greaterThan(0));
          }
        },
        timeout: const Timeout(Duration(minutes: 5)),
      );
    }
  }
}
