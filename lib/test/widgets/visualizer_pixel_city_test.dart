import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scene_spec.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

/// Builds a valid 3-pixels-per-texel packed CpuSurface (`A = 255`) with the
/// 256-entry palette in the top rows, matching Rust's `IsoCanvas::pack_cpu_surface`.
(int, int, Uint8List, List<double>) _buildTestSurface({
  int artW = 120,
  int artH = 80,
  int fillIndex = 10,
  int fillR = 220,
  int fillG = 60,
  int fillB = 90,
}) {
  final texW = ((artW + 2) ~/ 3).clamp(64, 4096);
  final palRows = (256 + texW - 1) ~/ texW;
  final texH = palRows + artH;
  final rgba = Uint8List(texW * texH * 4);

  // Fill alpha = 255 everywhere so Skia premultiplication cannot alter RGB.
  for (var i = 3; i < rgba.length; i += 4) {
    rgba[i] = 255;
  }
  // Write test palette entry at `fillIndex`.
  final po = fillIndex * 4;
  rgba[po] = fillR;
  rgba[po + 1] = fillG;
  rgba[po + 2] = fillB;
  rgba[po + 3] = 255;

  // Fill art pixel rows with `fillIndex` in all 3 lanes (R, G, B).
  for (var y = 0; y < artH; y++) {
    final row = (palRows + y) * texW;
    for (var tx = 0; tx < texW; tx++) {
      final o = (row + tx) * 4;
      rgba[o] = fillIndex;
      rgba[o + 1] = fillIndex;
      rgba[o + 2] = fillIndex;
      rgba[o + 3] = 255;
    }
  }

  final stateFloats = <double>[
    artW.toDouble(),
    artH.toDouble(),
    texW.toDouble(),
    texH.toDouble(),
    palRows.toDouble(),
    0.0, // fracX
    0.0, // fracY
    3.0, // pxScale
    0.0, // night
    0.0, // dusk
    0.0, // dawn
    0.0, // beat
  ];
  return (texW, texH, rgba, stateFloats);
}

VisualizerFrameSignal _frame({
  required int index,
  required int texW,
  required int texH,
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
  surfaceWidth: texW,
  surfaceHeight: texH,
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('Pixel City spec uses cpuSurface, pixelArt, and lite shader on T0/T1', () {
    final spec = SceneRegistry.pixelCity;
    expect(spec.pixelArt, isTrue);
    expect(spec.bypassToneMap, isTrue);
    final t0Passes = spec.passes
        .where((p) => p.minTier.number <= VisualizerTier.t0.number)
        .toList();
    expect(t0Passes.length, 1);
    final pass = t0Passes.single;
    expect(pass.inputs.any((i) => i is PassInputCpuSurface), isTrue);
    expect(
      pass.shaderAssetForTier(VisualizerTier.t0),
      'lib/shaders/visualizer/pixel_city_post_lite.frag',
    );
    expect(
      pass.shaderAssetForTier(VisualizerTier.t3),
      'lib/shaders/visualizer/pixel_city_post.frag',
    );
  });

  for (final tier in [VisualizerTier.t0, VisualizerTier.t3]) {
    test(
      'Pixel City renders packed 256-color CpuSurface through GPU palette lookup on $tier',
      () async {
        final (texW, texH, rgba, state) = _buildTestSurface(
          fillIndex: 42,
          fillR: 220,
          fillG: 64,
          fillB: 96,
        );
        final renderer = ShaderGraphRenderer(
          onFrameReady: (_) {},
          onPerfStats: (_) {},
          pace: TierFramePace(),
        );
        addTearDown(renderer.dispose);

        await renderer.prepareScene(SceneRegistry.pixelCity, tier: tier);
        // Allow async 1x1 warm draw to finish.
        await Future<void>.delayed(const Duration(milliseconds: 50));

        const viewSize = ui.Size(320, 240);
        final profile = TierProfile.forTier(tier);
        for (var i = 0; i < 4; i++) {
          renderer.renderFrame(
            spec: SceneRegistry.pixelCity,
            frame: _frame(
              index: i,
              texW: texW,
              texH: texH,
              state: state,
            ),
            surfaceBytes: rgba,
            size: viewSize,
            devicePixelRatio: 1.0,
            profile: profile,
            frameTime: Duration(milliseconds: i * 100),
          );
          await Future<void>.delayed(const Duration(milliseconds: 30));
        }

        final recorder = ui.PictureRecorder();
        renderer.paintComposite(ui.Canvas(recorder), viewSize);
        final picture = recorder.endRecording();
        final img = await picture.toImage(320, 240);
        final data = await img.toByteData(format: ui.ImageByteFormat.rawRgba);
        picture.dispose();
        img.dispose();

        expect(data, isNotNull);
        final bytes = data!.buffer.asUint8List();
        // Sample center pixel (minimal vignette & haze).
        final center = (120 * 320 + 160) * 4;
        final r = bytes[center];
        final g = bytes[center + 1];
        final b = bytes[center + 2];
        // Center pixel should reflect our palette entry (220, 64, 96): R dominant.
        expect(r, greaterThan(150));
        expect(r, greaterThan(g + 80));
        expect(r, greaterThan(b + 50));
      },
    );
  }
}
