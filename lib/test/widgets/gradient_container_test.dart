import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../widgets/cover_wall_background/gradient_container.dart';
import '../../widgets/cover_wall_background/gradient_noise.dart';
import '../../widgets/cover_wall_background/shader_sampler.dart';

// Counts how often the page around the gradient paints.
class _CountPaints extends SingleChildRenderObjectWidget {
  const _CountPaints({required super.child});

  @override
  _RenderCountPaints createRenderObject(BuildContext context) =>
      _RenderCountPaints();
}

class _RenderCountPaints extends RenderProxyBox {
  int paints = 0;

  @override
  void paint(PaintingContext context, Offset offset) {
    paints++;
    super.paint(context, offset);
  }
}

// The cover wall's gradient inside a layout builder, as the cover wall and
// the lyrics have it, on a page that is shown or hidden.
Widget _page({required bool shown}) {
  return FluentTheme(
    data: FluentThemeData(brightness: Brightness.dark),
    child: Directionality(
      textDirection: TextDirection.ltr,
      child: TickerMode(
        enabled: shown,
        child: Center(
          child: _CountPaints(
            child: SizedBox(
              width: 64,
              height: 48,
              child: LayoutBuilder(
                builder: (context, constraints) => const GradientContainer(
                  gradientParams: GradientParams(),
                  effectParams: EffectParams(),
                  color: Colors.white,
                  color2: Colors.black,
                  child: ColoredBox(color: Colors.white),
                ),
              ),
            ),
          ),
        ),
      ),
    ),
  );
}

// The shader loads from the asset bundle outside the fake clock.
Future<void> _loadShader(WidgetTester tester) async {
  for (
    var i = 0;
    i < 20 && find.byType(ShaderSampler).evaluate().isEmpty;
    i++
  ) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 50)),
    );
    await tester.pump();
  }
  expect(find.byType(ShaderSampler), findsOneWidget);
}

int _pagePaints(WidgetTester tester) =>
    tester.renderObject<_RenderCountPaints>(find.byType(_CountPaints)).paints;

void main() {
  testWidgets('the gradient moves without painting the page around it', (
    tester,
  ) async {
    await tester.pumpWidget(_page(shown: true));
    await _loadShader(tester);
    await tester.pump(const Duration(milliseconds: 35));
    final pagePaints = _pagePaints(tester);

    for (var i = 0; i < 10; i++) {
      await tester.binding.delayed(const Duration(milliseconds: 40));
      expect(tester.binding.hasScheduledFrame, isTrue);
      await tester.pump();
    }
    expect(_pagePaints(tester), pagePaints);

    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('the gradient asks for no frames while its page is hidden', (
    tester,
  ) async {
    await tester.pumpWidget(_page(shown: true));
    await _loadShader(tester);
    await tester.pump(const Duration(milliseconds: 35));
    await tester.binding.delayed(const Duration(milliseconds: 40));
    expect(tester.binding.hasScheduledFrame, isTrue);

    await tester.pumpWidget(_page(shown: false));
    await tester.pump(const Duration(milliseconds: 35));
    // Time passes with no frame drawn: nothing may ask for one.
    await tester.binding.delayed(const Duration(milliseconds: 500));
    expect(tester.binding.hasScheduledFrame, isFalse);

    await tester.pumpWidget(_page(shown: true));
    await tester.pump(const Duration(milliseconds: 35));
    await tester.binding.delayed(const Duration(milliseconds: 40));
    expect(tester.binding.hasScheduledFrame, isTrue);

    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('the gradient advances time at 0.1/s and disposes cleanly', (
    tester,
  ) async {
    await tester.pumpWidget(_page(shown: true));
    await _loadShader(tester);
    final state = tester.state<GradientContainerState>(
      find.byType(GradientContainer),
    );
    await tester.pump(const Duration(milliseconds: 35));
    final startTime = state.currentTime;

    for (var i = 0; i < 5; i++) {
      await tester.binding.delayed(const Duration(milliseconds: 40));
      expect(tester.binding.hasScheduledFrame, isTrue);
      await tester.pump();
    }

    // Five 40ms steps = 200ms => +0.020 time units.
    expect(state.currentTime - startTime, closeTo(0.02, 0.002));

    // Unmount cleanly while the ticker is active.
    await tester.pumpWidget(const SizedBox());
    expect(tester.takeException(), isNull);
  });

  testWidgets('the gradient captures a clipped child snapshot once across ticks', (
    tester,
  ) async {
    await tester.pumpWidget(
      FluentTheme(
        data: FluentThemeData(brightness: Brightness.dark),
        child: const Directionality(
          textDirection: TextDirection.ltr,
          child: TickerMode(
            enabled: true,
            child: Center(
              child: SizedBox(
                width: 64,
                height: 48,
                child: GradientContainer(
                  gradientParams: GradientParams(),
                  effectParams: EffectParams(),
                  color: Colors.white,
                  color2: Colors.black,
                  child: ClipRect(child: ColoredBox(color: Colors.white)),
                ),
              ),
            ),
          ),
        ),
      ),
    );
    await _loadShader(tester);
    await tester.pump(const Duration(milliseconds: 35));

    final renderSampler = tester.renderObject<RenderShaderSampler>(
      find.byType(ShaderSampler),
    );
    final samplerLayer = renderSampler.debugLayer! as ShaderSamplerLayer;
    expect(samplerLayer.childrenArePictures, isTrue);
    final initialSnapshots = samplerLayer.snapshotCount;
    expect(initialSnapshots, 1);

    for (var i = 0; i < 5; i++) {
      await tester.binding.delayed(const Duration(milliseconds: 40));
      expect(tester.binding.hasScheduledFrame, isTrue);
      await tester.pump();
    }

    expect(samplerLayer.snapshotCount, initialSnapshots);

    await tester.pumpWidget(const SizedBox());
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'ShaderSamplerLayer reuses cached picture across sibling repaints and clean addToScene calls',
    (tester) async {
      final repaint = ValueNotifier<int>(0);
      final siblingTick = ValueNotifier<int>(0);
      addTearDown(repaint.dispose);
      addTearDown(siblingTick.dispose);

      var builderCalls = 0;

      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: Row(
            children: [
              SizedBox(
                width: 64,
                height: 48,
                child: ShaderSampler(
                  (image, size, canvas) {
                    builderCalls++;
                    canvas.drawImageRect(
                      image,
                      Offset.zero &
                          Size(
                            image.width.toDouble(),
                            image.height.toDouble(),
                          ),
                      Offset.zero & size,
                      Paint(),
                    );
                  },
                  repaint: repaint,
                  child: const ColoredBox(color: Colors.white),
                ),
              ),
              RepaintBoundary(
                child: ValueListenableBuilder<int>(
                  valueListenable: siblingTick,
                  builder: (_, value, _) => ColoredBox(
                    color: value.isEven ? Colors.red : Colors.blue,
                    child: const SizedBox(width: 32, height: 32),
                  ),
                ),
              ),
            ],
          ),
        ),
      );

      final renderSampler = tester.renderObject<RenderShaderSampler>(
        find.byType(ShaderSampler),
      );
      final samplerLayer = renderSampler.debugLayer! as ShaderSamplerLayer;
      expect(builderCalls, 1);
      expect(samplerLayer.shaderDrawCount, 1);

      // 10 sibling RepaintBoundary repaints must reuse the cached ui.Picture.
      for (var i = 1; i <= 10; i++) {
        siblingTick.value = i;
        await tester.pump();
      }
      expect(builderCalls, 1);
      expect(samplerLayer.shaderDrawCount, 1);

      // 5 repeated clean addToScene() calls must also reuse it.
      for (var i = 0; i < 5; i++) {
        final sb = ui.SceneBuilder();
        samplerLayer.addToScene(sb);
        final scene = sb.build();
        scene.dispose();
      }
      expect(builderCalls, 1);
      expect(samplerLayer.shaderDrawCount, 1);

      // Notifying repaint invalidates once.
      repaint.value++;
      await tester.pump();
      expect(builderCalls, 2);
      expect(samplerLayer.shaderDrawCount, 2);

      await tester.pumpWidget(const SizedBox());
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'ShaderSamplerLayer cached picture has 0/255 pixel parity at dpr 1.0 and 2.5 with non-zero offset',
    (tester) async {
      final gradient = (await tester.runAsync(CoverWallGradient.load))!;
      addTearDown(gradient.dispose);

      Future<Uint8List> rasterize(
        void Function(ui.SceneBuilder sb) addLayer,
        int pixelWidth,
        int pixelHeight,
        double dpr,
      ) async {
        final sb = ui.SceneBuilder();
        sb.pushTransform(
          (Matrix4.diagonal3Values(dpr, dpr, 1)).storage,
        );
        addLayer(sb);
        sb.pop();
        final scene = sb.build();
        final image = scene.toImageSync(pixelWidth, pixelHeight);
        scene.dispose();
        final bytes = (await tester.runAsync(
          () => image.toByteData(format: ui.ImageByteFormat.rawRgba),
        ))!;
        image.dispose();
        return bytes.buffer.asUint8List();
      }

      int maxChannelDiff(Uint8List a, Uint8List b) {
        expect(a.length, b.length);
        var maxDiff = 0;
        for (var i = 0; i < a.length; i++) {
          final d = (a[i] - b[i]).abs();
          if (d > maxDiff) maxDiff = d;
        }
        return maxDiff;
      }

      const size = Size(64, 48);
      const offset = Offset(7, 5);
      const canvasW = 80;
      const canvasH = 64;
      const params = GradientParams();
      const effects = EffectParams();
      final lattice = NoiseLattice();

      for (final dpr in [1.0, 2.5]) {
        final pixelW = (canvasW * dpr).ceil();
        final pixelH = (canvasH * dpr).ceil();

        // Build a deterministic child picture layer.
        final childRec = ui.PictureRecorder();
        final childCanvas = Canvas(childRec);
        childCanvas.drawRect(
          Offset.zero & size,
          Paint()..color = const Color(0xFFCCCCCC),
        );
        childCanvas.drawRect(
          const Rect.fromLTWH(8, 6, 24, 20),
          Paint()..color = const Color(0xFF336699),
        );
        final childPicture = childRec.endRecording();

        // Also build a matching snapshot for direct reference rendering.
        final refSnapSb = ui.SceneBuilder();
        refSnapSb.pushTransform(Matrix4.diagonal3Values(dpr, dpr, 1).storage);
        refSnapSb.addPicture(Offset.zero, childPicture);
        refSnapSb.pop();
        final refSnapScene = refSnapSb.build();
        final refSnapshot = refSnapScene.toImageSync(
          (dpr * size.width).ceil(),
          (dpr * size.height).ceil(),
        );
        refSnapScene.dispose();

        var shaderTime = 0.25;
        final layer = ShaderSamplerLayer()
          ..offset = offset
          ..size = size
          ..devicePixelRatio = dpr
          ..builder = (image, sz, canvas) {
            gradient.paint(
              canvas,
              sz,
              image,
              time: shaderTime,
              mouse: const Offset(12, 9),
              gradientParams: params,
              effectParams: effects,
              color: const Color(0xFF0078D4),
              color2: const Color(0xFF06121F),
              isDark: true,
              lattice: lattice,
            );
          };
        layer.append(PictureLayer(Offset.zero & size)..picture = childPicture);

        // 1. Cache-miss frame at time = 0.25.
        final missBytes = await rasterize(layer.addToScene, pixelW, pixelH, dpr);
        expect(layer.shaderDrawCount, 1);

        // 2. Direct reference frame at time = 0.25.
        final directBytes = await rasterize((sb) {
          final rec = ui.PictureRecorder();
          gradient.paint(
            Canvas(rec),
            size,
            refSnapshot,
            time: 0.25,
            mouse: const Offset(12, 9),
            gradientParams: params,
            effectParams: effects,
            color: const Color(0xFF0078D4),
            color2: const Color(0xFF06121F),
            isDark: true,
            lattice: lattice,
          );
          final pic = rec.endRecording();
          sb.addPicture(offset, pic);
          pic.dispose();
        }, pixelW, pixelH, dpr);
        expect(maxChannelDiff(missBytes, directBytes), 0);

        // 3. Mutate the shared FragmentShader's uniforms to time = 1.75 directly,
        // then render a cache-hit frame from the layer without calling redraw().
        // If FragmentShader snapshots uniforms into ui.Picture, this must still
        // match time = 0.25 with 0/255 diff!
        final directUpdatedBytes = await rasterize((sb) {
          final rec = ui.PictureRecorder();
          gradient.paint(
            Canvas(rec),
            size,
            refSnapshot,
            time: 1.75,
            mouse: const Offset(12, 9),
            gradientParams: params,
            effectParams: effects,
            color: const Color(0xFF0078D4),
            color2: const Color(0xFF06121F),
            isDark: true,
            lattice: lattice,
          );
          final pic = rec.endRecording();
          sb.addPicture(offset, pic);
          pic.dispose();
        }, pixelW, pixelH, dpr);

        final hitBytes = await rasterize(layer.addToScene, pixelW, pixelH, dpr);
        expect(layer.shaderDrawCount, 1);
        expect(maxChannelDiff(hitBytes, missBytes), 0);
        expect(maxChannelDiff(hitBytes, directBytes), 0);

        // 4. Mark dirty via redraw() with time = 1.75 and verify new frame updates cleanly.
        shaderTime = 1.75;
        layer.redraw();
        final updatedBytes = await rasterize(
          layer.addToScene,
          pixelW,
          pixelH,
          dpr,
        );
        expect(layer.shaderDrawCount, 2);
        expect(maxChannelDiff(updatedBytes, directUpdatedBytes), 0);
        expect(maxChannelDiff(updatedBytes, missBytes), greaterThan(0));

        layer.dispose();
        refSnapshot.dispose();
      }
    },
  );
}
