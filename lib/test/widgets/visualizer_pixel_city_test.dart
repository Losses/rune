import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scene_spec.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

const _artW = 120;
const _artH = 80;
const _pxScale = 3.0;

/// The art pixel at column `x` and row `y` (row 0 at the bottom of the screen)
/// is coloured `(2x, 3y, 77)`, so a screen pixel tells which art pixel it shows.
Uint8List _artSurface() {
  final rgba = Uint8List(_artW * _artH * 4);
  for (var y = 0; y < _artH; y++) {
    for (var x = 0; x < _artW; x++) {
      final o = (y * _artW + x) * 4;
      rgba[o] = 2 * x;
      rgba[o + 1] = 3 * y;
      rgba[o + 2] = 77;
      rgba[o + 3] = 255;
    }
  }
  return rgba;
}

/// State floats: art size, sub-pixel scroll and screen pixels per art pixel.
List<double> _state({required double fracX, required double fracY}) => [
  _artW.toDouble(),
  _artH.toDouble(),
  fracX,
  fracY,
  _pxScale,
];

VisualizerFrameSignal _frame({
  required int index,
  required List<double> state,
}) => VisualizerFrameSignal(
  sceneName: 'Pixel City',
  time: index * 0.05,
  dt: 0.05,
  songTime: index * 0.05,
  seed: index,
  songSeed: 42,
  frameIndex: index,
  firstFrame: index == 0,
  coversCount: 0,
  quality: 1.0,
  accentR: 0.9,
  accentG: 0.3,
  accentB: 0.3,
  hasAccent: true,
  energy: 0.6,
  bass: 0.5,
  mid: 0.4,
  treble: 0.3,
  beat: 0.5,
  phase: 0.0,
  bpm: 120.0,
  onset: 0.0,
  isCoverWall: false,
  wantsCovers: false,
  musicFloats: const [],
  inputs: const [0.6, 0.5, 0.4, 0.3, 0.0, 12.0],
  params: const [0.0, 1.0, -1.0, 6.0, 18.0, 0.5],
  shot: const [],
  look: const [],
  post: const [],
  spectrum: const [],
  waveform: const [],
  state: state,
  transitionKind: -1,
  transitionProgress: 0.0,
  transitionSeed: 0,
  transitionColor: const [0.0, 0.0, 0.0, 1.0],
  transitionCutin: const [0.0, 0.0, 0.0, 0.0],
  transitionExtra: const [0.0, 0.0, 0.0, 0.0],
  surfaceWidth: _artW,
  surfaceHeight: _artH,
);

/// Renders four frames of the art surface and returns the composite as RGBA.
Future<Uint8List> _render(
  VisualizerTier tier,
  List<double> state,
  ui.Size viewSize,
) async {
  final renderer = ShaderGraphRenderer(
    onFrameReady: (_) {},
    onPerfStats: (_) {},
    pace: TierFramePace(),
  );
  addTearDown(renderer.dispose);

  await renderer.prepareScene(SceneRegistry.pixelCity, tier: tier);
  // Allow async 1x1 warm draw to finish.
  await Future<void>.delayed(const Duration(milliseconds: 50));

  final profile = TierProfile.forTier(tier);
  final rgba = _artSurface();
  for (var i = 0; i < 4; i++) {
    renderer.renderFrame(
      spec: SceneRegistry.pixelCity,
      frame: _frame(index: i, state: state),
      surfaceBytes: rgba,
      size: viewSize,
      devicePixelRatio: 1.0,
      profile: profile,
      frameTime: Duration(milliseconds: i * 100),
    );
    await Future<void>.delayed(const Duration(milliseconds: 30));
  }

  final w = viewSize.width.toInt();
  final h = viewSize.height.toInt();
  final recorder = ui.PictureRecorder();
  renderer.paintComposite(ui.Canvas(recorder), viewSize);
  final picture = recorder.endRecording();
  final img = await picture.toImage(w, h);
  final data = await img.toByteData(format: ui.ImageByteFormat.rawRgba);
  picture.dispose();
  img.dispose();
  expect(data, isNotNull);
  return data!.buffer.asUint8List();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('Pixel City draws the CPU surface in one pass on every tier', () {
    final spec = SceneRegistry.pixelCity;
    expect(spec.pixelArt, isTrue);
    expect(spec.bypassToneMap, isTrue);
    final pass = spec.passes.single;
    expect(pass.inputs.whereType<PassInputCpuSurface>().length, 1);
    for (final tier in VisualizerTier.values) {
      expect(
        pass.shaderAssetForTier(tier),
        'lib/shaders/visualizer/pixel_city_post.frag',
      );
    }
  });

  test(
    'Pixel City shows the art pixel under each screen pixel, shifted by the floored scroll',
    () async {
      // fracX * 3 = 1.5 and fracY * 3 = 1.02: both floor to one screen pixel.
      const viewSize = ui.Size(320, 240);
      final bytes = await _render(
        VisualizerTier.t3,
        _state(fracX: 0.5, fracY: 0.34),
        viewSize,
      );
      var wrong = 0;
      String? first;
      for (var top = 0; top < 240; top++) {
        for (var x = 0; x < 320; x++) {
          final up = 239 - top;
          final ax = ((x + 1 + 0.5) / _pxScale).floor().clamp(0, _artW - 1);
          final ay = ((up + 1 + 0.5) / _pxScale).floor().clamp(0, _artH - 1);
          final o = (top * 320 + x) * 4;
          final ok =
              (bytes[o] - 2 * ax).abs() <= 1 &&
              (bytes[o + 1] - 3 * ay).abs() <= 1 &&
              (bytes[o + 2] - 77).abs() <= 1;
          if (!ok) {
            wrong++;
            first ??=
                '($x, $top): ${bytes.sublist(o, o + 3)} for art ($ax, $ay)';
          }
        }
      }
      expect(wrong, 0, reason: 'first wrong pixel $first');
    },
  );

  test('Pixel City at T0 shows whole art pixels in order', () async {
    const viewSize = ui.Size(320, 240);
    final bytes = await _render(
      VisualizerTier.t0,
      _state(fracX: 0.0, fracY: 0.0),
      viewSize,
    );
    for (var top = 0; top < 240; top += 7) {
      var lastR = -1;
      for (var x = 0; x < 320; x += 5) {
        final o = (top * 320 + x) * 4;
        final r = bytes[o];
        final g = bytes[o + 1];
        expect((bytes[o + 2] - 77).abs(), lessThanOrEqualTo(1));
        expect(
          r.isEven && g % 3 == 0,
          isTrue,
          reason: 'art colour at ($x, $top)',
        );
        expect(r, greaterThanOrEqualTo(lastR));
        lastR = r;
      }
    }
  });
}
