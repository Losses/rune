import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

/// An 8x8 PNG of [color], as the runtime sends a playing cover.
Future<List<int>> _cover(ui.Color color) async {
  final recorder = ui.PictureRecorder();
  ui.Canvas(recorder).drawColor(color, ui.BlendMode.src);
  final picture = recorder.endRecording();
  final image = await picture.toImage(8, 8);
  picture.dispose();
  final bytes = await image.toByteData(format: ui.ImageByteFormat.png);
  image.dispose();
  return bytes!.buffer.asUint8List();
}

/// A frame of a fade transition: progress 0 is the kept frame the runtime
/// sends between transitions, and a new [seed] starts a transition.
VisualizerFrameSignal _frame({required int seed, double progress = 0.0}) {
  return VisualizerFrameSignal(
    sceneName: 'Armillary',
    time: 1.0,
    dt: 1 / 60,
    songTime: 1.0,
    seed: 1,
    songSeed: 1,
    frameIndex: 1,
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
    transitionProgress: progress,
    transitionSeed: seed,
    transitionColor: const [0.0, 0.0, 0.0, 1.0],
    transitionCutin: const [0.0, 0.0, 0.0, 0.0],
    transitionExtra: const [0.0, 0.0, 0.0, 0.0],
    surfaceWidth: 0,
    surfaceHeight: 0,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // A track change replaces the playing cover (CoverAtlas disposes the old
  // one at once) and starts a transition, which composites the last frame
  // into the held image. The last frame's snapshot must not paint the
  // disposed cover: on desktop (T2) that threw "Image has been disposed" in
  // _bindCompositeShader on every frame from then on.
  test(
    'a cover change before a transition leaves the last frame paintable',
    () async {
      var ready = Completer<void>();
      final renderer = ShaderGraphRenderer(
        onFrameReady: (_) {
          if (!ready.isCompleted) ready.complete();
        },
        onPerfStats: (_) {},
        pace: TierFramePace(),
      );
      var frameTime = Duration.zero;
      final profile = TierProfile.forTier(VisualizerTier.t2);
      final spec = SceneRegistry.armillary;
      await renderer.prepareScene(spec, tier: VisualizerTier.t2);

      // Renders [frame] until it is drawn: the first frames return early while
      // the state texture uploads, and each call waits out the frame-rate
      // throttle.
      Future<void> render(VisualizerFrameSignal frame) async {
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

      Future<void> playCover(ui.Color color) async {
        ready = Completer<void>();
        renderer.updateCovers(
          VisualizerCoversSignal(
            playingCover: await _cover(color),
            coverBytes: const [],
            coverLengths: const [],
          ),
        );
        await ready.future.timeout(const Duration(seconds: 30));
      }

      void paint() {
        final recorder = ui.PictureRecorder();
        renderer.paintComposite(ui.Canvas(recorder), const ui.Size(64, 48));
        recorder.endRecording().dispose();
      }

      await render(_frame(seed: 1));
      await playCover(const ui.Color(0xFFFF0000));
      await render(_frame(seed: 1));
      paint();

      await playCover(const ui.Color(0xFF0000FF));
      paint();
      await render(_frame(seed: 2));
      paint();
      await render(_frame(seed: 2, progress: 0.5));
      paint();

      renderer.dispose();
    },
    timeout: const Timeout(Duration(minutes: 5)),
  );
}
