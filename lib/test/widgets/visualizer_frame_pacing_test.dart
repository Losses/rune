import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

VisualizerFrameSignal _frame(int index) => VisualizerFrameSignal(
  sceneName: 'Armillary',
  time: 1.0 + index / 60,
  dt: 1 / 60,
  songTime: 1.0 + index / 60,
  seed: 1,
  songSeed: 1,
  frameIndex: index,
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

final _spec = SceneRegistry.armillary;
const _size = ui.Size(128, 96);

/// A renderer counting the frames it draws, with Armillary prepared.
(ShaderGraphRenderer, int Function()) _renderer(VisualizerTier tier) {
  var drawn = 0;
  final renderer = ShaderGraphRenderer(
    onFrameReady: (_) => drawn++,
    onPerfStats: (_) {},
    pace: TierFramePace(),
  );
  addTearDown(renderer.dispose);
  return (renderer, () => drawn);
}

void _render(
  ShaderGraphRenderer renderer,
  VisualizerFrameSignal frame,
  VisualizerTier tier,
  Duration frameTime,
) {
  renderer.renderFrame(
    spec: _spec,
    frame: frame,
    size: _size,
    devicePixelRatio: 1.0,
    profile: TierProfile.forTier(tier),
    frameTime: frameTime,
  );
}

/// Presents [frame] until it draws (the first frames wait out the state
/// texture's upload), advancing [frameTime] by [step] each try.
Future<Duration> _draw(
  ShaderGraphRenderer renderer,
  int Function() count,
  VisualizerFrameSignal frame,
  VisualizerTier tier,
  Duration frameTime,
  Duration step,
) async {
  final target = count() + 1;
  for (var i = 0; i < 200 && count() < target; i++) {
    await Future<void>.delayed(const Duration(milliseconds: 20));
    _render(renderer, frame, tier, frameTime += step);
  }
  expect(count(), target, reason: 'frame ${frame.frameIndex} never drew');
  return frameTime;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('the same engine frame presented again is not drawn again', () async {
    const tier = VisualizerTier.t3;
    final (renderer, count) = _renderer(tier);
    await renderer.prepareScene(_spec, tier: tier);

    const step = Duration(microseconds: 16667);
    var frameTime = await _draw(renderer, count, _frame(1), tier, Duration.zero, step);
    expect(count(), 1);

    // The engine's clock beat: the same frame arrives on later refreshes.
    for (var i = 0; i < 5; i++) {
      _render(renderer, _frame(1), tier, frameTime += step);
    }
    expect(count(), 1, reason: 'a repeated frame ran the passes again');
  });

  test('a new frame draws on the next refresh even mid-upload', () async {
    const tier = VisualizerTier.t3;
    final (renderer, count) = _renderer(tier);
    await renderer.prepareScene(_spec, tier: tier);

    const step = Duration(microseconds: 16667);
    var frameTime = await _draw(renderer, count, _frame(1), tier, Duration.zero, step);
    expect(count(), 1);

    // Frame 2 draws at once with frame 1's texture (its own still uploading),
    // then draws again once its texture lands: no frame is dropped.
    _render(renderer, _frame(2), tier, frameTime += step);
    expect(count(), 2);
    await Future<void>.delayed(const Duration(milliseconds: 100));
    _render(renderer, _frame(2), tier, frameTime += step);
    expect(count(), 3, reason: 'the landed state texture was not drawn');

    // And once more it is stable.
    _render(renderer, _frame(2), tier, frameTime += step);
    expect(count(), 3);
  });

  // On a 144 Hz screen the pace's 60 fps period (14.17 ms) only marks every
  // third refresh due, which drew 60 fps as 48. T3 draws on content instead,
  // so every new engine frame draws on the refresh it arrives.
  test('T3 draws every new frame on a 144 Hz screen', () async {
    const tier = VisualizerTier.t3;
    final (renderer, count) = _renderer(tier);
    await renderer.prepareScene(_spec, tier: tier);

    const step = Duration(microseconds: 6944); // 144 Hz
    var frameTime = await _draw(renderer, count, _frame(0), tier, Duration.zero, step);
    expect(count(), 1);

    for (var i = 1; i <= 6; i++) {
      _render(renderer, _frame(i), tier, frameTime += step);
    }
    expect(count(), 7, reason: 'new frames were throttled to the pace period');
  });

  // T0 still keeps to its 20 fps: a new frame on every 60 Hz refresh draws
  // only on every third one.
  test('T0 still throttles new frames to its rate', () async {
    const tier = VisualizerTier.t0;
    final (renderer, count) = _renderer(tier);
    await renderer.prepareScene(_spec, tier: tier);

    const step = Duration(microseconds: 16667); // 60 Hz
    var frameTime = await _draw(renderer, count, _frame(0), tier, Duration.zero, step);
    final afterWarmup = count();

    for (var i = 1; i <= 9; i++) {
      _render(renderer, _frame(i), tier, frameTime += step);
    }
    // Nine refreshes at 60 Hz draw three frames at 20 fps, not nine.
    expect(count() - afterWarmup, 3);
  });
}