import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/pixel_surface_renderer.dart';
import 'package:rune/widgets/visualizer/engine/scene_spec.dart';
import 'package:rune/widgets/visualizer/engine/scenes/scene_registry.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';
import 'package:rune/widgets/visualizer/visualizer_render_size.dart';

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

/// State floats: art size, sub-pixel scroll, screen pixels per art pixel, and
/// the physical canvas (`screenW`, `screenH`) this art was rasterized for.
List<double> _state({
  required double fracX,
  required double fracY,
  double screenW = 320,
  double screenH = 240,
  double artW = 120,
  double artH = 80,
  double pxScale = _pxScale,
}) => [artW, artH, fracX, fracY, pxScale, screenW, screenH];

VisualizerFrameSignal _frame({
  required int index,
  required List<double> state,
}) => VisualizerFrameSignal(
  sceneName: 'City Craft',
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
  final renderer = PixelSurfaceRenderer(
    onFrameReady: (_) {},
    onPerfStats: (_) {},
    pace: TierFramePace(),
  );
  addTearDown(renderer.dispose);

  await renderer.prepareScene(SceneRegistry.cityCraft);

  final profile = TierProfile.forTier(tier);
  final rgba = _artSurface();
  for (var i = 0; i < 4; i++) {
    renderer.renderFrame(
      spec: SceneRegistry.cityCraft,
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
  renderer.paint(ui.Canvas(recorder), viewSize);
  final picture = recorder.endRecording();
  final img = await picture.toImage(w, h);
  final data = await img.toByteData(format: ui.ImageByteFormat.rawRgba);
  picture.dispose();
  img.dispose();
  expect(data, isNotNull);
  return data!.buffer.asUint8List();
}

/// An art surface whose pixel `(x, y)` is `((7x)&255, (13y)&255, 77)`. The
/// multipliers are coprime to 256, so neighbouring art pixels always differ in
/// colour and a mis-scaled boundary is visible.
Uint8List _artSurfaceOf(int w, int h) {
  final rgba = Uint8List(w * h * 4);
  for (var y = 0; y < h; y++) {
    for (var x = 0; x < w; x++) {
      final o = (y * w + x) * 4;
      rgba[o] = (7 * x) & 255;
      rgba[o + 1] = (13 * y) & 255;
      rgba[o + 2] = 77;
      rgba[o + 3] = 255;
    }
  }
  return rgba;
}

VisualizerFrameSignal _frameOf({
  required int index,
  required List<double> state,
  required int artW,
  required int artH,
}) => _frame(index: index, state: state).copyWith(
  surfaceWidth: artW,
  surfaceHeight: artH,
);

/// Renders the CPU surface at the true physical canvas (logical size × dpr)
/// and paints it the way the app does — into a logical canvas rasterized at
/// physical resolution — returning the physical pixels and their dimensions.
Future<(Uint8List, int, int)> _renderPhysical({
  required VisualizerTier tier,
  required List<double> state,
  required ui.Size logicalSize,
  required double dpr,
  required int artW,
  required int artH,
}) async {
  final renderer = PixelSurfaceRenderer(
    onFrameReady: (_) {},
    onPerfStats: (_) {},
    pace: TierFramePace(),
  );
  addTearDown(renderer.dispose);
  await renderer.prepareScene(SceneRegistry.cityCraft);

  final profile = TierProfile.forTier(tier);
  final surface = _artSurfaceOf(artW, artH);
  for (var i = 0; i < 4; i++) {
    renderer.renderFrame(
      spec: SceneRegistry.cityCraft,
      frame: _frameOf(index: i, state: state, artW: artW, artH: artH),
      surfaceBytes: surface,
      size: logicalSize,
      devicePixelRatio: dpr,
      profile: profile,
      frameTime: Duration(milliseconds: i * 100),
    );
    await Future<void>.delayed(const Duration(milliseconds: 30));
  }

  final (physW, physH) = visualizerPhysicalSize(logicalSize, dpr);
  final recorder = ui.PictureRecorder();
  renderer.paint(ui.Canvas(recorder), ui.Size(physW.toDouble(), physH.toDouble()));
  final picture = recorder.endRecording();
  final img = await picture.toImage(physW, physH);
  final data = await img.toByteData(format: ui.ImageByteFormat.rawRgba);
  picture.dispose();
  img.dispose();
  expect(data, isNotNull);
  return (data!.buffer.asUint8List(), physW, physH);
}

/// The art pixel the post pass must show at physical pixel `(x, top)`, given
/// the whole-pixel scroll `off` and the integer `pxScale`.
(int, int) _expectedArt(
  int x,
  int top,
  int physH,
  double pxScale,
  int offX,
  int offY,
  int artW,
  int artH,
) {
  final up = physH - 1 - top;
  final ax = ((x + offX + 0.5) / pxScale).floor().clamp(0, artW - 1);
  final ay = ((up + offY + 0.5) / pxScale).floor().clamp(0, artH - 1);
  return (ax, ay);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('City Craft uses the CPU surface backend at physical size', () {
    final spec = SceneRegistry.cityCraft;
    expect(spec.pixelArt, isTrue);
    expect(spec.backend, SceneBackend.cpuSurface);
    expect(spec.isCpuSurface, isTrue);
    expect(spec.isNativeGl, isFalse);
    expect(spec.rendersAtPhysicalSize, isTrue);
    expect(
      kPixelSurfaceShaderAsset,
      'lib/shaders/visualizer/pixel_surface_post.frag',
    );
  });

  test('a picture that cannot be uploaded is tried again, then reported', () async {
    final recorder = ui.PictureRecorder();
    ui.Canvas(recorder);
    final picture = await recorder.endRecording().toImage(1, 1);
    addTearDown(picture.dispose);
    var failing = 2;
    var tries = 0;
    final errors = <String?>[];
    late final PixelSurfaceRenderer renderer;
    renderer = PixelSurfaceRenderer(
      onFrameReady: (_) {},
      onPerfStats: (_) {},
      onUploadErrorChanged: () =>
          errors.add(renderer.sceneError(SceneRegistry.cityCraft)),
      decodeSurface: (bytes, width, height) async {
        tries++;
        if (failing-- > 0) throw StateError('no memory');
        return picture.clone();
      },
      pace: TierFramePace(),
    );
    addTearDown(renderer.dispose);
    await renderer.prepareScene(SceneRegistry.cityCraft);
    Future<void> show(int index) async {
      renderer.renderFrame(
        spec: SceneRegistry.cityCraft,
        frame: _frame(index: index, state: _state(fracX: 0, fracY: 0)),
        surfaceBytes: _artSurface(),
        size: const ui.Size(320, 240),
        devicePixelRatio: 1.0,
        profile: TierProfile.forTier(VisualizerTier.values.first),
        frameTime: Duration(milliseconds: index * 100),
      );
      await pumpEventQueue();
    }

    // One picture, as while the music is paused.
    await show(0);
    expect((tries, renderer.debugSurfaceUploads), (3, 1));
    expect(errors, isEmpty);

    expect(renderer.debugSceneId, isNotNull);
    failing = 3;
    await show(1);
    expect((tries, renderer.debugSurfaceUploads), (6, 1));
    expect(errors, [contains('no memory')]);
    // Nor does the last picture stay.
    expect(renderer.debugSceneId, isNull);

    await show(2);
    expect(renderer.debugSurfaceUploads, 2);
    expect(errors, [contains('no memory'), null]);
  });

  test('City Craft uploads one CPU surface per frame with no state texture', () async {
    final renderer = PixelSurfaceRenderer(
      onFrameReady: (_) {},
      onPerfStats: (_) {},
      pace: TierFramePace(),
    );
    addTearDown(renderer.dispose);
    const tier = VisualizerTier.t3;
    await renderer.prepareScene(SceneRegistry.cityCraft);

    final profile = TierProfile.forTier(tier);
    final rgba = _artSurface();
    const frames = 4;
    for (var i = 0; i < frames; i++) {
      renderer.renderFrame(
        spec: SceneRegistry.cityCraft,
        frame: _frame(index: i, state: _state(fracX: 0.0, fracY: 0.0)),
        surfaceBytes: rgba,
        size: const ui.Size(320, 240),
        devicePixelRatio: 1.0,
        profile: profile,
        frameTime: Duration(milliseconds: i * 100),
      );
      await Future<void>.delayed(const Duration(milliseconds: 30));
    }

    expect(renderer.debugSurfaceUploads, frames);
    expect(renderer.debugSurfaceImage, isNotNull);
    expect(renderer.debugSurfaceImage!.width, _artW);
    expect(renderer.debugSurfaceImage!.height, _artH);
    expect(renderer.debugUniforms, isNotNull);
    expect(renderer.debugSceneId, SceneRegistry.cityCraft.id);
  });

  test(
    'City Craft shows the art pixel under each screen pixel, shifted by the floored scroll',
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

  test(
    'City Craft draws a tile of lyrics from above the art over it',
    () async {
      // A tile of 12x6 texels, two a font pixel and one font pixel of margin,
      // with its lower left font pixel at (40, 30) in the art: 4x1 font pixels
      // with the margin around them, one font pixel to an art pixel.
      const tileW = 12, tileH = 6, sheetH = _artH + tileH;
      final art = _artSurface();
      final sheet = Uint8List(_artW * sheetH * 4)..setRange(0, art.length, art);
      for (var y = 0; y < tileH; y++) {
        for (var x = 0; x < tileW; x++) {
          final o = ((_artH + y) * _artW + x) * 4;
          // Solid on the left. On the right a glow, which adds light and
          // covers nothing: its alpha is below its colour.
          sheet.setRange(
            o,
            o + 4,
            x < tileW / 2 ? [250, 10, 200, 255] : [20, 30, 40, 0],
          );
        }
      }
      final state = [
        ..._state(fracX: 0, fracY: 0),
        1.0, _artW.toDouble(), sheetH.toDouble(), 2.0, 1.0, //
        40.0, 30.0, tileW.toDouble(), tileH.toDouble(), //
        1.0, 0.0, 0.0, 1.0, //
        _artH.toDouble(), 0.0, 0.0, 0.0,
      ];
      final renderer = PixelSurfaceRenderer(
        onFrameReady: (_) {},
        onPerfStats: (_) {},
        pace: TierFramePace(),
      );
      addTearDown(renderer.dispose);
      await renderer.prepareScene(SceneRegistry.cityCraft);
      const size = ui.Size(320, 240);
      for (var i = 0; i < 4; i++) {
        renderer.renderFrame(
          spec: SceneRegistry.cityCraft,
          frame: _frameOf(index: i, state: state, artW: _artW, artH: sheetH),
          surfaceBytes: sheet,
          size: size,
          devicePixelRatio: 1.0,
          profile: TierProfile.forTier(VisualizerTier.t3),
          frameTime: Duration(milliseconds: i * 100),
        );
        await Future<void>.delayed(const Duration(milliseconds: 30));
      }
      final recorder = ui.PictureRecorder();
      renderer.paint(ui.Canvas(recorder), size);
      final picture = recorder.endRecording();
      final image = await picture.toImage(320, 240);
      final data = await image.toByteData(format: ui.ImageByteFormat.rawRgba);
      picture.dispose();
      image.dispose();
      final bytes = data!.buffer.asUint8List();

      for (var ay = 0; ay < 80; ay++) {
        for (var ax = 0; ax < 106; ax++) {
          final lyric = ax >= 39 && ax < 42 && ay >= 29 && ay < 32;
          final glow = ax >= 42 && ax < 45 && ay >= 29 && ay < 32;
          final want = lyric
              ? [250, 10, 200]
              : glow
              ? [2 * ax + 20, 3 * ay + 30, 77 + 40]
              : [2 * ax, 3 * ay, 77];
          final o = ((239 - (ay * 3 + 1)) * 320 + ax * 3 + 1) * 4;
          for (var c = 0; c < 3; c++) {
            expect(
              (bytes[o + c] - want[c]).abs(),
              lessThanOrEqualTo(1),
              reason: 'art pixel ($ax, $ay): ${bytes.sublist(o, o + 3)}',
            );
          }
        }
      }
    },
  );

  test('City Craft at T0 shows whole art pixels in order', () async {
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

  // On a HiDPI, non-1080p physical canvas the art must scale by a whole number
  // of physical pixels: every art pixel is exactly pxScale×pxScale physical
  // pixels, with no N / N+1 width alternation (the old second nearest-neighbour
  // resize made the pixels crawl while the camera scrolled).
  for (final (tier, artW, artH, pxScale) in [
    (VisualizerTier.t0, 215, 121, 12),
    (VisualizerTier.t1, 321, 181, 8),
    (VisualizerTier.t2, 367, 207, 7),
    (VisualizerTier.t3, 428, 241, 6),
  ]) {
    test('City Craft on $tier at dpr 1.5 2560x1440 keeps ${pxScale}px blocks', () async {
      const physW = 2560;
      const physH = 1440;
      const dpr = 1.5;
      final (bytes, w, h) = await _renderPhysical(
        tier: tier,
        state: _state(
          fracX: 0.0,
          fracY: 0.0,
          screenW: physW.toDouble(),
          screenH: physH.toDouble(),
          artW: artW.toDouble(),
          artH: artH.toDouble(),
          pxScale: pxScale.toDouble(),
        ),
        logicalSize: const ui.Size(physW / dpr, physH / dpr),
        dpr: dpr,
        artW: artW,
        artH: artH,
      );
      expect((w, h), (physW, physH));
      // The art covers the canvas, so no edge pixel is stretched.
      expect(artW * pxScale, greaterThanOrEqualTo(physW));
      expect(artH * pxScale, greaterThanOrEqualTo(physH));

      var wrong = 0;
      String? first;
      for (var top = 0; top < physH; top++) {
        for (var x = 0; x < physW; x++) {
          final (ax, ay) = _expectedArt(
            x, top, physH, pxScale.toDouble(), 0, 0, artW, artH,
          );
          final o = (top * physW + x) * 4;
          final ok =
              (bytes[o] - ((7 * ax) & 255)).abs() <= 1 &&
              (bytes[o + 1] - ((13 * ay) & 255)).abs() <= 1 &&
              (bytes[o + 2] - 77).abs() <= 1;
          if (!ok) {
            wrong++;
            first ??= '($x,$top): ${bytes.sublist(o, o + 3)} '
                'want art ($ax,$ay) = '
                '${(7 * ax) & 255},${(13 * ay) & 255},77';
          }
        }
      }
      expect(wrong, 0, reason: 'first mis-scaled pixel $first');

      // Every art column runs for exactly pxScale physical pixels (the last,
      // clamped column may be shorter): no N / N+1 alternation.
      const top = physH ~/ 2;
      var run = 0;
      var lastAx = -1;
      for (var x = 0; x < physW; x++) {
        final (ax, _) = _expectedArt(
          x, top, physH, pxScale.toDouble(), 0, 0, artW, artH,
        );
        if (ax != lastAx) {
          if (lastAx >= 0 && lastAx < artW - 1) {
            expect(run, pxScale, reason: 'column $lastAx run $run at row $top');
          }
          run = 0;
          lastAx = ax;
        }
        run++;
      }
    });
  }

  // While the window is dragged, the out pass already sees the new physical
  // canvas but Rust's surface + head are still the old frame's. The pass must
  // stretch that stale frame over the whole canvas: centering it left margins
  // that clamp filled with smeared edge-pixel stripes (and a paused worker
  // could stay stuck on that picture). Once the matching frame lands
  // (target == uSize) the strict integer pxScale mapping must return.
  test('City Craft resize transient covers the canvas without edge smears', () async {
    const oldW = 1920, oldH = 1080;
    const artW = 481, artH = 271, pxScale = 4;
    final state = _state(
      fracX: 0.0,
      fracY: 0.0,
      screenW: oldW.toDouble(),
      screenH: oldH.toDouble(),
      artW: artW.toDouble(),
      artH: artH.toDouble(),
      pxScale: pxScale.toDouble(),
    );

    for (final (newW, newH) in [(2560, 1440), (2562, 1442), (1600, 900)]) {
      final (bytes, w, h) = await _renderPhysical(
        tier: VisualizerTier.t3,
        state: state,
        logicalSize: ui.Size(newW.toDouble(), newH.toDouble()),
        dpr: 1.0,
        artW: artW,
        artH: artH,
      );
      expect((w, h), (newW, newH));

      bool shows(int o, int ax, int ay) =>
          (bytes[o] - ((7 * ax) & 255)).abs() <= 1 &&
          (bytes[o + 1] - ((13 * ay) & 255)).abs() <= 1 &&
          (bytes[o + 2] - 77).abs() <= 1;

      var wrong = 0;
      String? first;
      for (var top = 0; top < newH; top++) {
        for (var x = 0; x < newW; x++) {
          // The stale frame stretched to the new canvas. The shader works in
          // float32, so a texel boundary may land one art pixel off the double
          // math here; allow that neighbour, nothing further.
          final px = (x * oldW / newW).floor();
          final py = ((newH - 1 - top) * oldH / newH).floor();
          final ax = ((px + 0.5) / pxScale).floor().clamp(0, artW - 1);
          final ay = ((py + 0.5) / pxScale).floor().clamp(0, artH - 1);
          final o = (top * newW + x) * 4;
          final ok =
              shows(o, ax, ay) ||
              shows(o, (ax - 1).clamp(0, artW - 1), ay) ||
              shows(o, (ax + 1).clamp(0, artW - 1), ay) ||
              shows(o, ax, (ay - 1).clamp(0, artH - 1)) ||
              shows(o, ax, (ay + 1).clamp(0, artH - 1));
          if (!ok) {
            wrong++;
            first ??= '($x,$top): ${bytes.sublist(o, o + 3)} '
                'want art ($ax,$ay)';
          }
        }
      }
      expect(wrong, 0, reason: 'transient $newW x$newH first wrong $first');

      if (newW > oldW && newH > oldH) {
        // The margins the old centering left must show real picture, not one
        // clamped edge pixel smeared across: many distinct art columns in the
        // left margin and art rows in the bottom margin.
        final marginX = (newW - oldW) ~/ 2;
        final marginY = (newH - oldH) ~/ 2;
        final midRow = newH ~/ 2;
        final columns = <int>{};
        for (var x = 0; x < marginX; x++) {
          columns.add(bytes[(midRow * newW + x) * 4]);
        }
        expect(
          columns.length,
          greaterThan(8),
          reason: 'left margin smeared one edge pixel ($newW x$newH)',
        );
        final midCol = newW ~/ 2;
        final rows = <int>{};
        for (var top = newH - marginY; top < newH; top++) {
          rows.add(bytes[(top * newW + midCol) * 4 + 1]);
        }
        expect(
          rows.length,
          greaterThan(8),
          reason: 'bottom margin smeared one edge pixel ($newW x$newH)',
        );
      }
    }

    // The matching frame lands: target == uSize again, and every art column
    // runs for exactly pxScale physical pixels (strict integer scale back).
    const newW = 2560, newH = 1440;
    const matchArtW = 428, matchArtH = 241, matchScale = 6;
    final (bytes, w, h) = await _renderPhysical(
      tier: VisualizerTier.t3,
      state: _state(
        fracX: 0.0,
        fracY: 0.0,
        screenW: newW.toDouble(),
        screenH: newH.toDouble(),
        artW: matchArtW.toDouble(),
        artH: matchArtH.toDouble(),
        pxScale: matchScale.toDouble(),
      ),
      logicalSize: ui.Size(newW.toDouble(), newH.toDouble()),
      dpr: 1.0,
      artW: matchArtW,
      artH: matchArtH,
    );
    expect((w, h), (newW, newH));
    const top = newH ~/ 2;
    var run = 0;
    var lastAx = -1;
    for (var x = 0; x < newW; x++) {
      final (ax, ay) = _expectedArt(
        x, top, newH, matchScale.toDouble(), 0, 0, matchArtW, matchArtH,
      );
      final o = (top * newW + x) * 4;
      expect((bytes[o] - ((7 * ax) & 255)).abs(), lessThanOrEqualTo(1));
      expect((bytes[o + 1] - ((13 * ay) & 255)).abs(), lessThanOrEqualTo(1));
      if (ax != lastAx) {
        if (lastAx >= 0 && lastAx < matchArtW - 1) {
          expect(run, matchScale, reason: 'column $lastAx run $run after resize');
        }
        run = 0;
        lastAx = ax;
      }
      run++;
    }
  });
}
