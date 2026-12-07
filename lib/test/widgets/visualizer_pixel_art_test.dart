import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';
import 'package:rune/widgets/visualizer/visualizer_render_size.dart';

/// The Radxa ZERO 3's screen.
const _screen = ui.Size(640, 480);

VisualizerFrameSignal _frame(double time) => VisualizerFrameSignal(
  sceneName: 'Paperclip',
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

/// Paperclip drawn on [tier] and painted over the whole screen, as RGBA.
Future<Uint8List> _paint(VisualizerTier tier) async {
  var drawn = Completer<void>();
  final renderer = ShaderGraphRenderer(
    onFrameReady: (_) {
      if (!drawn.isCompleted) drawn.complete();
    },
    onPerfStats: (_) {},
    pace: TierFramePace(),
  );
  addTearDown(renderer.dispose);
  final spec = SceneRegistry.paperclip;
  await renderer.prepareScene(spec, tier: tier);
  var frameTime = Duration.zero;
  // The first frames return early while the state texture uploads.
  for (var i = 0; i < 200 && !drawn.isCompleted; i++) {
    await Future<void>.delayed(const Duration(milliseconds: 40));
    renderer.renderFrame(
      spec: spec,
      frame: _frame(1.0 + i / 20),
      size: _screen,
      devicePixelRatio: 1.0,
      profile: TierProfile.forTier(tier),
      frameTime: frameTime += const Duration(milliseconds: 60),
    );
  }
  expect(drawn.isCompleted, isTrue, reason: 'the frame was never drawn');

  final recorder = ui.PictureRecorder();
  renderer.paintComposite(ui.Canvas(recorder), _screen);
  final picture = recorder.endRecording();
  final image = await picture.toImage(
    _screen.width.toInt(),
    _screen.height.toInt(),
  );
  picture.dispose();
  final rgba = (await image.toByteData())!.buffer.asUint8List();
  image.dispose();
  return rgba;
}

/// Of the blocks of [size] screen pixels from the top left: those whose
/// pixels are not all one colour, and those of one colour whose right-hand
/// neighbour is of another.
(int, int) _blocks(Uint8List rgba, int size) {
  final width = _screen.width.toInt();
  final height = _screen.height.toInt();
  final pixels = ByteData.sublistView(rgba);
  int at(int x, int y) => pixels.getUint32((y * width + x) * 4);
  var mixed = 0;
  var edges = 0;
  for (var by = 0; by + size <= height; by += size) {
    for (var bx = 0; bx + size <= width; bx += size) {
      final first = at(bx, by);
      var same = true;
      for (var y = by; y < by + size && same; y++) {
        for (var x = bx; x < bx + size && same; x++) {
          same = at(x, y) == first;
        }
      }
      if (!same) {
        mixed++;
      } else if (bx + size < width && at(bx + size, by) != first) {
        edges++;
      }
    }
  }
  return (mixed, edges);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('Paperclip draws a quarter of the screen on every tier', () {
    final screen = visualizerRenderSize(_screen, 1.0);
    expect(screen, (640, 480));
    for (final tier in VisualizerTier.values) {
      final scene = TierProfile.forTier(tier).resolveRenderSize(_screen, 1.0);
      for (final pass in SceneRegistry.paperclip.passes) {
        expect(pass.sizeFor(tier, sceneSize: scene, screenSize: screen), (
          160,
          120,
        ), reason: '${pass.id} on $tier');
      }
    }
    // Other scenes keep the tier's scale: Torii Sea on T0 draws 0.75 of
    // 224x168.
    final t0 = TierProfile.forTier(
      VisualizerTier.t0,
    ).resolveRenderSize(_screen, 1.0);
    expect(t0, (224, 168));
    expect(
      SceneRegistry.toriiSea.passes.single.sizeFor(
        VisualizerTier.t0,
        sceneSize: t0,
        screenSize: screen,
      ),
      (168, 126),
    );
  });

  // Paperclip is pixel art, a picture of a quarter of the screen. On T0 it
  // was drawn at a quarter of T0's 0.35 and smoothed up to the screen:
  // pixels 11.4 screen pixels wide with blurred edges.
  for (final tier in [VisualizerTier.t0, VisualizerTier.t3]) {
    test('on $tier Paperclip shows sharp pixels four screen pixels wide', () {
      return () async {
        final rgba = await _paint(tier);
        final (mixed, edges) = _blocks(rgba, 4);
        final (mixedBy8, _) = _blocks(rgba, 8);
        // One colour in every 4 by 4 block, and the dither sets many blocks
        // apart from their neighbours.
        expect(mixed, 0);
        expect(edges, greaterThan(1000));
        // Pixels no larger: many 8 by 8 blocks hold more than one colour
        // (half of them here; with pixels 16 wide, 320 of 4800).
        expect(mixedBy8, greaterThan(1000));
      }();
    }, timeout: const Timeout(Duration(minutes: 3)));
  }
}
