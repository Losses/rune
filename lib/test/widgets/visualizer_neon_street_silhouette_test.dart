import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/shader_graph_renderer.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

const _screen = ui.Size(640, 480);

VisualizerFrameSignal _frame(double time) {
  final state = List<double>.filled(2848, 0.5);
  state[0] = 0.0;
  state[1] = 1.7;
  state[2] = 0.0;
  state[3] = 0.0;
  state[4] = 0.0;
  state[5] = 0.0;
  state[6] = 1.0;
  state[7] = 3.0;
  return VisualizerFrameSignal(
    sceneName: 'Neon Street',
    time: time,
    dt: 1 / 60,
    songTime: time,
    seed: 1,
    songSeed: 1,
    frameIndex: (time * 60).round(),
    firstFrame: false,
    coversCount: 0,
    quality: 0.45,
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
    state: state,
    transitionKind: -1,
    transitionProgress: 0.0,
    transitionSeed: 0,
    transitionColor: const [0.0, 0.0, 0.0, 1.0],
    transitionCutin: const [0.0, 0.0, 0.0, 0.0],
    transitionExtra: const [0.0, 0.0, 0.0, 0.0],
    surfaceWidth: 0,
    surfaceHeight: 0,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  test('neon street mobile tier keeps depth and colour silhouettes together',
      () async {
    var drawn = Completer<void>();
    final renderer = ShaderGraphRenderer(
      onFrameReady: (_) {
        if (!drawn.isCompleted) drawn.complete();
      },
      onPerfStats: (_) {},
      pace: TierFramePace(),
    );
    addTearDown(renderer.dispose);
    final ids = <String>[];
    final images = <ui.Image>[];
    renderer.debugOnPassInputs = (id, _) => ids.add(id);
    renderer.debugOnPassImage = (img) => images.add(img.clone());
    addTearDown(() {
      for (final i in images) {
        i.dispose();
      }
    });
    final spec = SceneRegistry.neonStreet;
    const tier = VisualizerTier.t1;
    await renderer.prepareScene(spec, tier: tier);
    var frameTime = Duration.zero;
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
    expect(drawn.isCompleted, isTrue);
    expect(ids, contains('depth'));
    expect(ids, contains('street'));
    final depthImg = images[ids.lastIndexOf('depth')];
    final streetImg = images[ids.lastIndexOf('street')];
    final d = (await depthImg.toByteData())!.buffer.asUint8List();
    final s = (await streetImg.toByteData())!.buffer.asUint8List();
    const g = 48;
    int depthHit(int x, int y) {
      final px = (x * depthImg.width ~/ g);
      final py = (y * depthImg.height ~/ g);
      final norm = d[(py * depthImg.width + px) * 4] / 255.0;
      return norm < 0.95 ? 1 : 0;
    }

    int streetHit(int x, int y) {
      final px = (x * streetImg.width ~/ g);
      final py = (y * streetImg.height ~/ g);
      final o = (py * streetImg.width + px) * 4;
      final luma = (s[o] + s[o + 1] + s[o + 2]) / 3.0 / 255.0;
      return luma > 0.28 ? 1 : 0;
    }

    var inter = 0, union = 0, dh = 0, sh = 0;
    for (var y = 0; y < g; y++) {
      for (var x = 0; x < g; x++) {
        final a = depthHit(x, y);
        final b = streetHit(x, y);
        dh += a;
        sh += b;
        if (a == 1 && b == 1) inter++;
        if (a == 1 || b == 1) union++;
      }
    }
    // On a fp32 host the mobile-tier depth pass and colour pass agree on what
    // is solid: the graph is coherent, so the phone-only tearing is a precision
    // effect, not a pass-graph effect. Guard that coherence.
    expect(dh, greaterThan(0), reason: 'depth pass found no geometry');
    expect(sh, greaterThan(0), reason: 'street pass found no geometry');
    expect(union, greaterThan(0));
    expect(
      inter / union,
      greaterThan(0.5),
      reason: 'depth and colour silhouettes disagree on the mobile tier',
    );
  }, timeout: const Timeout(Duration(minutes: 3)));
}