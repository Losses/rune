import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../screens/lyrics/widgets/gradient_mask.dart';

Widget _wrap(Widget child) {
  return FluentTheme(
    data: FluentThemeData(brightness: Brightness.dark),
    child: Directionality(
      textDirection: TextDirection.ltr,
      child: Center(child: child),
    ),
  );
}

int _countShaderMaskLayers(Layer? root) {
  if (root == null) return 0;
  var count = root is ShaderMaskLayer ? 1 : 0;
  if (root is ContainerLayer) {
    var child = root.firstChild;
    while (child != null) {
      count += _countShaderMaskLayers(child);
      child = child.nextSibling;
    }
  }
  return count;
}

Future<Uint8List> _captureRgba(
  WidgetTester tester,
  GlobalKey boundaryKey,
) async {
  final boundary =
      boundaryKey.currentContext!.findRenderObject()! as RenderRepaintBoundary;
  final image = await tester.runAsync(() => boundary.toImage(pixelRatio: 1.0));
  final byteData = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.rawRgba),
  );
  image!.dispose();
  return byteData!.buffer.asUint8List();
}

Widget _buildItem({
  required Color color,
  required double height,
}) {
  return SizedBox(
    width: 200,
    height: height,
    child: DecoratedBox(
      decoration: BoxDecoration(
        color: color,
        gradient: LinearGradient(
          begin: Alignment.centerLeft,
          end: Alignment.centerRight,
          colors: [color, const Color(0xFFFFD54F)],
        ),
      ),
    ),
  );
}

void main() {
  testWidgets(
    'GradientMask preserves dstIn blend mode and reuses shader for identical bounds',
    (tester) async {
      await tester.pumpWidget(
        _wrap(
          const SizedBox(
            width: 200,
            height: 100,
            child: GradientMask(
              percentage: 30,
              child: ColoredBox(color: Colors.white),
            ),
          ),
        ),
      );

      final mask1 = tester.widget<ShaderMask>(find.byType(ShaderMask));
      expect(mask1.blendMode, BlendMode.dstIn);

      const boundsA = Rect.fromLTWH(0, 0, 200, 100);
      const boundsB = Rect.fromLTWH(0, 0, 240, 100);

      final shader1 = mask1.shaderCallback(boundsA);
      final shader2 = mask1.shaderCallback(boundsA);
      expect(identical(shader1, shader2), isTrue);

      final shader3 = mask1.shaderCallback(boundsB);
      expect(identical(shader1, shader3), isFalse);

      final shader4 = mask1.shaderCallback(boundsB);
      expect(identical(shader3, shader4), isTrue);

      // Changing percentage invalidates the cached shader even for identical bounds.
      await tester.pumpWidget(
        _wrap(
          const SizedBox(
            width: 200,
            height: 100,
            child: GradientMask(
              percentage: 20,
              child: ColoredBox(color: Colors.white),
            ),
          ),
        ),
      );

      final mask2 = tester.widget<ShaderMask>(find.byType(ShaderMask));
      final shader5 = mask2.shaderCallback(boundsB);
      expect(identical(shader3, shader5), isFalse);
    },
  );

  testWidgets(
    'ViewportGradientMaskItem matches legacy full-viewport GradientMask pixel-for-pixel (maxChannelDiff <= 1)',
    (tester) async {
      final legacyKey = GlobalKey();
      final scopedKey = GlobalKey();
      final viewportKey = GlobalKey();

      final topChild = _buildItem(color: const Color(0xFF42A5F5), height: 80);
      final midChild = _buildItem(color: const Color(0xFFEF5350), height: 60);
      final botChild = _buildItem(color: const Color(0xFF66BB6A), height: 80);

      await tester.pumpWidget(
        _wrap(
          Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              RepaintBoundary(
                key: legacyKey,
                child: SizedBox(
                  width: 200,
                  height: 400,
                  child: GradientMask(
                    percentage: 30,
                    child: Stack(
                      children: [
                        Positioned(top: 0, left: 0, child: topChild),
                        Positioned(top: 150, left: 0, child: midChild),
                        Positioned(top: 320, left: 0, child: botChild),
                      ],
                    ),
                  ),
                ),
              ),
              RepaintBoundary(
                key: scopedKey,
                child: ViewportGradientMaskScope(
                  viewportKey: viewportKey,
                  percentage: 30,
                  bleed: 30,
                  child: SizedBox(
                    key: viewportKey,
                    width: 200,
                    height: 400,
                    child: Stack(
                      children: [
                        Positioned(
                          top: 0,
                          left: 0,
                          child: ViewportGradientMaskItem(child: topChild),
                        ),
                        Positioned(
                          top: 150,
                          left: 0,
                          child: ViewportGradientMaskItem(child: midChild),
                        ),
                        Positioned(
                          top: 320,
                          left: 0,
                          child: ViewportGradientMaskItem(child: botChild),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      );
      await tester.pump();

      final legacyBytes = await _captureRgba(tester, legacyKey);
      final scopedBytes = await _captureRgba(tester, scopedKey);

      expect(scopedBytes.length, legacyBytes.length);

      var maxChannelDiff = 0;
      for (var i = 0; i < legacyBytes.length; i++) {
        final diff = (legacyBytes[i] - scopedBytes[i]).abs();
        if (diff > maxChannelDiff) {
          maxChannelDiff = diff;
        }
      }

      // Log exact max pixel diff for verification.
      // ignore: avoid_print
      print('PIXEL_PARITY_MAX_CHANNEL_DIFF=$maxChannelDiff');
      expect(maxChannelDiff, lessThanOrEqualTo(1));
    },
  );

  testWidgets(
    'centered item pushes zero ShaderMaskLayer while top/bottom items push ShaderMaskLayers',
    (tester) async {
      final viewportKey = GlobalKey();
      final topBoundaryKey = GlobalKey();
      final midBoundaryKey = GlobalKey();
      final botBoundaryKey = GlobalKey();

      await tester.pumpWidget(
        _wrap(
          ViewportGradientMaskScope(
            viewportKey: viewportKey,
            percentage: 30,
            child: SizedBox(
              key: viewportKey,
              width: 200,
              height: 400,
              child: Stack(
                children: [
                  Positioned(
                    top: 0,
                    left: 0,
                    child: RepaintBoundary(
                      key: topBoundaryKey,
                      child: ViewportGradientMaskItem(
                        child: _buildItem(
                          color: const Color(0xFF42A5F5),
                          height: 80,
                        ),
                      ),
                    ),
                  ),
                  Positioned(
                    top: 155,
                    left: 0,
                    child: RepaintBoundary(
                      key: midBoundaryKey,
                      child: ViewportGradientMaskItem(
                        child: _buildItem(
                          color: const Color(0xFFEF5350),
                          height: 60,
                        ),
                      ),
                    ),
                  ),
                  Positioned(
                    top: 320,
                    left: 0,
                    child: RepaintBoundary(
                      key: botBoundaryKey,
                      child: ViewportGradientMaskItem(
                        child: _buildItem(
                          color: const Color(0xFF66BB6A),
                          height: 80,
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pump();

      final topLayer =
          (topBoundaryKey.currentContext!.findRenderObject()!
                  as RenderRepaintBoundary)
              .debugLayer;
      final midLayer =
          (midBoundaryKey.currentContext!.findRenderObject()!
                  as RenderRepaintBoundary)
              .debugLayer;
      final botLayer =
          (botBoundaryKey.currentContext!.findRenderObject()!
                  as RenderRepaintBoundary)
              .debugLayer;

      expect(_countShaderMaskLayers(topLayer), 1);
      expect(_countShaderMaskLayers(midLayer), 0);
      expect(_countShaderMaskLayers(botLayer), 1);
    },
  );

  testWidgets(
    'scrolling a centered item into the top fade band dynamically activates ShaderMaskLayer',
    (tester) async {
      final viewportKey = GlobalKey();
      final targetBoundaryKey = GlobalKey();
      final scrollController = ScrollController();
      addTearDown(scrollController.dispose);

      await tester.pumpWidget(
        _wrap(
          ViewportGradientMaskScope(
            viewportKey: viewportKey,
            percentage: 30,
            scrollListenable: scrollController,
            child: SizedBox(
              key: viewportKey,
              width: 200,
              height: 400,
              child: ListView(
                controller: scrollController,
                children: [
                  const SizedBox(height: 160),
                  RepaintBoundary(
                    key: targetBoundaryKey,
                    child: ViewportGradientMaskItem(
                      child: _buildItem(
                        color: const Color(0xFFEF5350),
                        height: 60,
                      ),
                    ),
                  ),
                  const SizedBox(height: 600),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pump();

      // Initially at y=160..220 inside 400px viewport (solid band with 32px bleed is 152..248).
      final initialLayer =
          (targetBoundaryKey.currentContext!.findRenderObject()!
                  as RenderRepaintBoundary)
              .debugLayer;
      expect(_countShaderMaskLayers(initialLayer), 0);

      // Scroll up by 100px so item moves to y=60..120 (inside top 30% fade band).
      scrollController.jumpTo(100);
      await tester.pump();

      final scrolledLayer =
          (targetBoundaryKey.currentContext!.findRenderObject()!
                  as RenderRepaintBoundary)
              .debugLayer;
      expect(_countShaderMaskLayers(scrolledLayer), 1);

      // Scroll back so item returns to solid band -> ShaderMaskLayer is removed.
      scrollController.jumpTo(0);
      await tester.pump();

      final restoredLayer =
          (targetBoundaryKey.currentContext!.findRenderObject()!
                  as RenderRepaintBoundary)
              .debugLayer;
      expect(_countShaderMaskLayers(restoredLayer), 0);
    },
  );

  testWidgets(
    'off-viewport items release ShaderMaskLayer and partially visible items clamp maskRect to viewport',
    (tester) async {
      final viewportKey = GlobalKey();
      final aboveKey = GlobalKey();
      final partialTopKey = GlobalKey();
      final belowKey = GlobalKey();

      await tester.pumpWidget(
        _wrap(
          ViewportGradientMaskScope(
            viewportKey: viewportKey,
            percentage: 30,
            bleed: 32,
            child: SizedBox(
              key: viewportKey,
              width: 200,
              height: 400,
              child: Stack(
                clipBehavior: Clip.none,
                children: [
                  // Completely above viewport: bottom (-40) + bleed (32) = -8 <= 0.
                  Positioned(
                    top: -100,
                    left: 0,
                    child: RepaintBoundary(
                      key: aboveKey,
                      child: ViewportGradientMaskItem(
                        child: _buildItem(
                          color: const Color(0xFF42A5F5),
                          height: 60,
                        ),
                      ),
                    ),
                  ),
                  // Partially inside top fade band: y=-20..40 inside 200x400 viewport.
                  Positioned(
                    top: -20,
                    left: 0,
                    child: RepaintBoundary(
                      key: partialTopKey,
                      child: ViewportGradientMaskItem(
                        child: _buildItem(
                          color: const Color(0xFFEF5350),
                          height: 60,
                        ),
                      ),
                    ),
                  ),
                  // Completely below viewport: top (440) - bleed (32) = 408 >= 400.
                  Positioned(
                    top: 440,
                    left: 0,
                    child: RepaintBoundary(
                      key: belowKey,
                      child: ViewportGradientMaskItem(
                        child: _buildItem(
                          color: const Color(0xFF66BB6A),
                          height: 60,
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pump();

      final aboveLayer =
          (aboveKey.currentContext!.findRenderObject()! as RenderRepaintBoundary)
              .debugLayer;
      final partialTopLayer =
          (partialTopKey.currentContext!.findRenderObject()!
                  as RenderRepaintBoundary)
              .debugLayer;
      final belowLayer =
          (belowKey.currentContext!.findRenderObject()! as RenderRepaintBoundary)
              .debugLayer;

      expect(_countShaderMaskLayers(aboveLayer), 0);
      expect(_countShaderMaskLayers(belowLayer), 0);
      expect(_countShaderMaskLayers(partialTopLayer), 1);

      // Find the ShaderMaskLayer and verify its maskRect is clamped to the viewport
      // horizontally (width == 200, not 264) and vertically (top == 20 in child coords
      // corresponding to viewport y == 0, bottom == 92 corresponding to viewport y == 72).
      ShaderMaskLayer? findMask(Layer? root) {
        if (root is ShaderMaskLayer) return root;
        if (root is ContainerLayer) {
          var child = root.firstChild;
          while (child != null) {
            final found = findMask(child);
            if (found != null) return found;
            child = child.nextSibling;
          }
        }
        return null;
      }

      final maskLayer = findMask(partialTopLayer)!;
      expect(maskLayer.maskRect, const Rect.fromLTRB(0, 20, 200, 92));
    },
  );
}
