import 'dart:math';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:vector_math/vector_math_64.dart' hide Colors;

import 'branding_assets.dart';
import 'branding_timeline_controller.dart';
import 'widgets/map_flare_alpha.dart';

/// Evaluates an eased interval `[startMs, endMs]` on the 4000ms branding
/// timeline and interpolates linearly between [begin] and [end].
double _evalInterval(
  double positionMs,
  double startMs,
  double endMs,
  double begin,
  double end,
) {
  if (positionMs <= startMs) {
    return begin;
  }
  if (positionMs >= endMs) {
    return end;
  }
  final t = (positionMs - startMs) / (endMs - startMs);
  final curved = Curves.ease.transform(t);
  return ui.lerpDouble(begin, end, curved)!;
}

/// Single-pass [CustomPainter] branding renderer backed by pre-baked textures
/// and a 4-level disk blur pyramid.
///
/// Executes zero `saveLayer`s and zero widget rebuilds per frame, multiplying
/// `totalOpacity` directly into each layer's paint alpha and issuing only 3-5
/// `drawImageRect` calls (plus an additive lens flare pass while `t <= 2500ms`).
class BrandingAnimationImplementation extends StatelessWidget {
  const BrandingAnimationImplementation({
    super.key,
    required this.timeline,
    required this.assets,
    required this.scale,
  });

  final BrandingTimelineController timeline;
  final BrandingBakedAssets? assets;
  final double scale;

  @override
  Widget build(BuildContext context) {
    final baked = assets;
    if (baked == null) {
      return const SizedBox.expand();
    }

    return RepaintBoundary(
      child: CustomPaint(
        painter: _BrandingCanvasPainter(
          timeline: timeline,
          assets: baked,
          scale: scale,
        ),
        size: Size.infinite,
      ),
    );
  }
}

class _BrandingCanvasPainter extends CustomPainter {
  _BrandingCanvasPainter({
    required this.timeline,
    required this.assets,
    required this.scale,
  }) : super(repaint: timeline);

  final BrandingTimelineController timeline;
  final BrandingBakedAssets assets;
  final double scale;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) {
      return;
    }

    final t = timeline.positionMs;
    final totalOpacity = _evalInterval(t, 3500.0, 4000.0, 1.0, 0.0);
    if (totalOpacity <= 0.001) {
      return;
    }

    final flareX = _evalInterval(t, 0.0, 2500.0, -1.0, 1.0);
    final diskOpacity = _evalInterval(t, 0.0, 2500.0, 0.0, 1.0);
    final diskBlur = _evalInterval(t, 0.0, 2500.0, 40.0, 0.0);
    final diskSize = _evalInterval(t, 0.0, 2500.0, 2.0, 0.7);
    final diskRotation = _evalInterval(t, 0.0, 2500.0, pi, 0.0);

    final boxOpacity = _evalInterval(t, 2050.0, 3000.0, 0.0, 1.0);
    final boxTranslate = _evalInterval(t, 2050.0, 3000.0, 100.0, 10.0);

    final logoSize = _evalInterval(t, 2550.0, 3500.0, 1.0, 0.75);
    final logoTranslate = _evalInterval(t, 2550.0, 3500.0, 0.0, -60.0);

    final textOpacity = _evalInterval(t, 3000.0, 3500.0, 0.0, 1.0);
    final textTranslate = _evalInterval(t, 3000.0, 3500.0, 190.0, 170.0);

    final totalSize = _evalInterval(t, 3500.0, 4000.0, 1.0, 0.9);

    final centerX = size.width * 0.5;
    final centerY = size.height * 0.5;
    final combinedScale = scale * totalSize;

    // 1. Logo stack (disk + box + branding text), zero saveLayer.
    canvas.save();
    canvas.translate(centerX, centerY);
    canvas.scale(combinedScale, combinedScale);

    final logoMatrix = Matrix4.identity()
      ..setEntry(3, 2, 0.001)
      ..scaleByDouble(logoSize, logoSize, logoSize, 1.0)
      ..translateByVector3(Vector3(0.0, logoTranslate, 0.0));
    canvas.transform(logoMatrix.storage);

    // 1a. Disk (cross-fade adjacent levels of the pre-baked blur pyramid).
    final effectiveDiskAlpha = (diskOpacity * totalOpacity).clamp(0.0, 1.0);
    if (effectiveDiskAlpha > 0.001) {
      canvas.save();
      final diskMatrix = Matrix4.identity()
        ..setEntry(3, 2, 0.001)
        ..scaleByDouble(diskSize, diskSize, diskSize, 1.0)
        ..rotateZ(diskRotation);
      canvas.transform(diskMatrix.storage);

      final blend = computeBlurPyramidBlend(diskBlur);
      if (blend.lowerIndex == blend.upperIndex) {
        _drawDiskLevel(
          canvas,
          assets.diskLevels[blend.lowerIndex],
          effectiveDiskAlpha,
        );
      } else {
        final lowerAlpha = effectiveDiskAlpha * blend.lowerWeight;
        final upperAlpha = effectiveDiskAlpha * blend.upperWeight;
        if (lowerAlpha > 0.001) {
          _drawDiskLevel(
            canvas,
            assets.diskLevels[blend.lowerIndex],
            lowerAlpha,
          );
        }
        if (upperAlpha > 0.001) {
          _drawDiskLevel(
            canvas,
            assets.diskLevels[blend.upperIndex],
            upperAlpha,
          );
        }
      }
      canvas.restore();
    }

    // 1b. Box (gradient pre-baked into the texture, no ShaderMask).
    final effectiveBoxAlpha = (boxOpacity * totalOpacity).clamp(0.0, 1.0);
    if (effectiveBoxAlpha > 0.001) {
      canvas.save();
      final boxMatrix = Matrix4.identity()
        ..setEntry(3, 2, 0.001)
        ..translateByDouble(boxTranslate, 0.0, 0.0, 1.0);
      canvas.transform(boxMatrix.storage);
      _drawCenteredImage(
        canvas,
        assets.boxImage,
        300.0,
        effectiveBoxAlpha,
      );
      canvas.restore();
    }

    // 1c. Branding text.
    final effectiveTextAlpha = (textOpacity * totalOpacity).clamp(0.0, 1.0);
    if (effectiveTextAlpha > 0.001) {
      canvas.save();
      canvas.translate(0.0, textTranslate);
      _drawCenteredImage(
        canvas,
        assets.textImage,
        160.0,
        effectiveTextAlpha,
      );
      canvas.restore();
    }

    canvas.restore();

    // 2. Standalone additive lens flare overlay (skipped once t > 2500ms or alpha <= 0).
    final flareShader = assets.flareShader;
    if (flareShader != null && t <= 2500.0) {
      final flareAlpha =
          mapFlareAlpha((flareX + 1.0) * 0.5, 0.1).clamp(0.0, 1.0) *
          totalOpacity;
      if (flareAlpha > 0.001) {
        final mouseX = centerX + 160.0 * combinedScale * flareX;
        final mouseY = centerY;
        flareShader
          ..setFloat(0, size.width)
          ..setFloat(1, size.height)
          ..setFloat(2, flareAlpha)
          ..setFloat(3, mouseX)
          ..setFloat(4, mouseY);
        canvas.drawRect(
          Offset.zero & size,
          Paint()
            ..shader = flareShader
            ..blendMode = BlendMode.plus,
        );
      }
    }
  }

  void _drawDiskLevel(Canvas canvas, DiskPyramidLevel level, double alpha) {
    final half = 180.0 + level.logicalPadding;
    final src = Rect.fromLTWH(
      0,
      0,
      level.image.width.toDouble(),
      level.image.height.toDouble(),
    );
    final dst = Rect.fromLTRB(-half, -half, half, half);
    canvas.drawImageRect(
      level.image,
      src,
      dst,
      Paint()
        ..color = Color.fromRGBO(255, 255, 255, alpha)
        ..filterQuality = FilterQuality.medium,
    );
  }

  void _drawCenteredImage(
    Canvas canvas,
    ui.Image image,
    double logicalSize,
    double alpha,
  ) {
    final half = logicalSize * 0.5;
    final src = Rect.fromLTWH(
      0,
      0,
      image.width.toDouble(),
      image.height.toDouble(),
    );
    final dst = Rect.fromLTRB(-half, -half, half, half);
    canvas.drawImageRect(
      image,
      src,
      dst,
      Paint()
        ..color = Color.fromRGBO(255, 255, 255, alpha)
        ..filterQuality = FilterQuality.medium,
    );
  }

  @override
  bool shouldRepaint(covariant _BrandingCanvasPainter oldDelegate) {
    return oldDelegate.timeline != timeline ||
        oldDelegate.assets != assets ||
        oldDelegate.scale != scale;
  }
}
