import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_svg/flutter_svg.dart';

/// Blur sigma levels for the pre-baked disk blur pyramid.
const List<double> kDiskBlurPyramidSigmas = <double>[0.0, 6.0, 16.0, 40.0];

/// Relative rasterization resolution scale for each blur pyramid level.
const List<double> kDiskBlurPyramidScales = <double>[1.0, 0.5, 0.25, 0.25];

/// Cross-fade blend parameters between two adjacent blur pyramid levels.
@immutable
class BlurPyramidBlend {
  const BlurPyramidBlend({
    required this.lowerIndex,
    required this.upperIndex,
    required this.upperWeight,
  });

  final int lowerIndex;
  final int upperIndex;
  final double upperWeight;

  double get lowerWeight => 1.0 - upperWeight;
}

/// Computes the two adjacent pyramid levels and interpolation weight for a
/// target Gaussian blur [sigma] in `[0, 40]`.
BlurPyramidBlend computeBlurPyramidBlend(double sigma) {
  if (sigma <= kDiskBlurPyramidSigmas.first) {
    return const BlurPyramidBlend(
      lowerIndex: 0,
      upperIndex: 0,
      upperWeight: 0.0,
    );
  }
  final last = kDiskBlurPyramidSigmas.length - 1;
  if (sigma >= kDiskBlurPyramidSigmas[last]) {
    return BlurPyramidBlend(
      lowerIndex: last,
      upperIndex: last,
      upperWeight: 0.0,
    );
  }
  for (var i = 0; i < last; i++) {
    final lo = kDiskBlurPyramidSigmas[i];
    final hi = kDiskBlurPyramidSigmas[i + 1];
    if (sigma <= hi) {
      final weight = (sigma - lo) / (hi - lo);
      return BlurPyramidBlend(
        lowerIndex: i,
        upperIndex: i + 1,
        upperWeight: weight.clamp(0.0, 1.0),
      );
    }
  }
  return BlurPyramidBlend(
    lowerIndex: last,
    upperIndex: last,
    upperWeight: 0.0,
  );
}

/// One pre-baked level of the disk blur pyramid.
class DiskPyramidLevel {
  const DiskPyramidLevel({
    required this.image,
    required this.sigma,
    required this.logicalPadding,
  });

  final ui.Image image;
  final double sigma;
  final double logicalPadding;

  void dispose() => image.dispose();
}

/// Pre-baked GPU textures and shader for the single-pass branding renderer.
///
/// Rasterizing the SVGs, blur pyramid, and box gradient once before frame 0
/// eliminates every per-frame `saveLayer`, Gaussian blur convolution, and
/// `ShaderMask` pass during the animation.
class BrandingBakedAssets {
  BrandingBakedAssets({
    required this.diskLevels,
    required this.boxImage,
    required this.textImage,
    required this.flareShader,
    required this.accentColor,
    required this.inactiveColor,
    required this.rasterScale,
  });

  final List<DiskPyramidLevel> diskLevels;
  final ui.Image boxImage;
  final ui.Image textImage;
  final ui.FragmentShader? flareShader;
  final Color accentColor;
  final Color inactiveColor;
  final double rasterScale;

  bool _disposed = false;

  void dispose() {
    if (_disposed) {
      return;
    }
    _disposed = true;
    for (final level in diskLevels) {
      level.dispose();
    }
    boxImage.dispose();
    textImage.dispose();
    flareShader?.dispose();
  }

  /// Pre-bakes all branding textures at [rasterScale] (clamped to the actual
  /// viewport physical scale) and loads the standalone lens-flare shader.
  static Future<BrandingBakedAssets> bake({
    required Color accentColor,
    required Color inactiveColor,
    required double rasterScale,
  }) async {
    final clampedScale = rasterScale.clamp(0.5, 3.0);

    final borderInfo = await vg.loadPicture(
      const SvgAssetLoader('assets/disk-border.svg'),
      null,
    );
    final centerInfo = await vg.loadPicture(
      const SvgAssetLoader('assets/disk-center.svg'),
      null,
    );
    final boxInfo = await vg.loadPicture(
      const SvgAssetLoader('assets/box.svg'),
      null,
    );
    final textInfo = await vg.loadPicture(
      const SvgAssetLoader('assets/branding-text.svg'),
      null,
    );

    final diskLevels = <DiskPyramidLevel>[];
    ui.Image? boxImage;
    ui.Image? textImage;
    ui.FragmentShader? flareShader;

    try {
      for (var i = 0; i < kDiskBlurPyramidSigmas.length; i++) {
        final sigma = kDiskBlurPyramidSigmas[i];
        final relScale = kDiskBlurPyramidScales[i];
        final level = await _bakeDiskLevel(
          borderInfo: borderInfo,
          centerInfo: centerInfo,
          accentColor: accentColor,
          sigma: sigma,
          pixelScale: clampedScale * relScale,
        );
        diskLevels.add(level);
      }

      boxImage = await _bakeBoxImage(
        boxInfo: boxInfo,
        pixelScale: clampedScale,
      );

      textImage = await _bakeTextImage(
        textInfo: textInfo,
        inactiveColor: inactiveColor,
        pixelScale: clampedScale,
      );

      try {
        final program = await ui.FragmentProgram.fromAsset(
          'lib/shaders/lens_flare.frag',
        );
        flareShader = program.fragmentShader();
      } catch (_) {
        // If shader compilation is unavailable (e.g. headless test), keep
        // rendering the logo cleanly without the flare overlay.
        flareShader = null;
      }

      return BrandingBakedAssets(
        diskLevels: diskLevels,
        boxImage: boxImage,
        textImage: textImage,
        flareShader: flareShader,
        accentColor: accentColor,
        inactiveColor: inactiveColor,
        rasterScale: clampedScale,
      );
    } catch (_) {
      for (final level in diskLevels) {
        level.dispose();
      }
      boxImage?.dispose();
      textImage?.dispose();
      flareShader?.dispose();
      rethrow;
    } finally {
      borderInfo.picture.dispose();
      centerInfo.picture.dispose();
      boxInfo.picture.dispose();
      textInfo.picture.dispose();
    }
  }

  static Future<DiskPyramidLevel> _bakeDiskLevel({
    required PictureInfo borderInfo,
    required PictureInfo centerInfo,
    required Color accentColor,
    required double sigma,
    required double pixelScale,
  }) async {
    const double logicalSize = 360.0;
    final double padding = sigma == 0.0 ? 0.0 : (sigma * 2.5).ceilToDouble();
    final double totalLogical = logicalSize + padding * 2.0;
    final int imgDim = (totalLogical * pixelScale).ceil().clamp(16, 1024);
    final double drawScale = imgDim / totalLogical;

    final recorder = ui.PictureRecorder();
    final canvas = Canvas(
      recorder,
      Rect.fromLTWH(0, 0, imgDim.toDouble(), imgDim.toDouble()),
    );

    canvas.scale(drawScale, drawScale);
    if (sigma > 0.0) {
      canvas.saveLayer(
        Rect.fromLTWH(0, 0, totalLogical, totalLogical),
        Paint()
          ..imageFilter = ui.ImageFilter.blur(sigmaX: sigma, sigmaY: sigma),
      );
    }

    canvas.translate(padding, padding);

    // Draw accent-tinted disk border.
    canvas.saveLayer(
      const Rect.fromLTWH(0, 0, logicalSize, logicalSize),
      Paint()..colorFilter = ColorFilter.mode(accentColor, BlendMode.srcIn),
    );
    _drawPictureFitted(canvas, borderInfo, const Size(logicalSize, logicalSize));
    canvas.restore();

    // Draw disk center on top.
    _drawPictureFitted(canvas, centerInfo, const Size(logicalSize, logicalSize));

    if (sigma > 0.0) {
      canvas.restore();
    }

    final picture = recorder.endRecording();
    try {
      final image = await picture.toImage(imgDim, imgDim);
      return DiskPyramidLevel(
        image: image,
        sigma: sigma,
        logicalPadding: padding,
      );
    } finally {
      picture.dispose();
    }
  }

  static Future<ui.Image> _bakeBoxImage({
    required PictureInfo boxInfo,
    required double pixelScale,
  }) async {
    const double logicalSize = 300.0;
    final int imgDim = (logicalSize * pixelScale).ceil().clamp(16, 1024);
    final double drawScale = imgDim / logicalSize;

    final recorder = ui.PictureRecorder();
    final canvas = Canvas(
      recorder,
      Rect.fromLTWH(0, 0, imgDim.toDouble(), imgDim.toDouble()),
    );
    canvas.scale(drawScale, drawScale);

    const bounds = Rect.fromLTWH(0, 0, logicalSize, logicalSize);
    // One-time saveLayer during pre-bake to bake the dstIn gradient directly
    // into the cached texture, eliminating ShaderMask at runtime.
    canvas.saveLayer(bounds, Paint());
    _drawPictureFitted(canvas, boxInfo, const Size(logicalSize, logicalSize));
    canvas.drawRect(
      bounds,
      Paint()
        ..blendMode = BlendMode.dstIn
        ..shader = LinearGradient(
          colors: <Color>[
            Colors.black.withAlpha(240),
            Colors.black,
            Colors.black,
          ],
        ).createShader(bounds),
    );
    canvas.restore();

    final picture = recorder.endRecording();
    try {
      return await picture.toImage(imgDim, imgDim);
    } finally {
      picture.dispose();
    }
  }

  static Future<ui.Image> _bakeTextImage({
    required PictureInfo textInfo,
    required Color inactiveColor,
    required double pixelScale,
  }) async {
    const double logicalSize = 160.0;
    final int imgDim = (logicalSize * pixelScale).ceil().clamp(16, 512);
    final double drawScale = imgDim / logicalSize;

    final recorder = ui.PictureRecorder();
    final canvas = Canvas(
      recorder,
      Rect.fromLTWH(0, 0, imgDim.toDouble(), imgDim.toDouble()),
    );
    canvas.scale(drawScale, drawScale);

    canvas.saveLayer(
      const Rect.fromLTWH(0, 0, logicalSize, logicalSize),
      Paint()..colorFilter = ColorFilter.mode(inactiveColor, BlendMode.srcIn),
    );
    _drawPictureFitted(canvas, textInfo, const Size(logicalSize, logicalSize));
    canvas.restore();

    final picture = recorder.endRecording();
    try {
      return await picture.toImage(imgDim, imgDim);
    } finally {
      picture.dispose();
    }
  }

  static void _drawPictureFitted(
    Canvas canvas,
    PictureInfo info,
    Size targetSize,
  ) {
    final srcSize = info.size;
    if (srcSize.width <= 0 || srcSize.height <= 0) {
      canvas.drawPicture(info.picture);
      return;
    }
    canvas.save();
    canvas.scale(
      targetSize.width / srcSize.width,
      targetSize.height / srcSize.height,
    );
    canvas.drawPicture(info.picture);
    canvas.restore();
  }
}
