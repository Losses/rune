import 'dart:math';
import 'dart:ui';

/// Physical texture pixels from local layout units and effective pixel density.
/// Root scaling shrinks layout and grows density by reciprocal amounts, so it
/// does not reduce the resolution of a surface occupying the same window area.
/// Keep the existing GPU budget and Windows readback row-alignment contract.
(int, int) visualizerRenderSize(Size logicalSize, double effectiveDpr) {
  if (!logicalSize.isFinite ||
      logicalSize.isEmpty ||
      !effectiveDpr.isFinite ||
      effectiveDpr <= 0) {
    throw ArgumentError(
      'Visualizer size and density must be finite and positive',
    );
  }
  final width = logicalSize.width * effectiveDpr;
  final height = logicalSize.height * effectiveDpr;
  final factor = min(1.0, min(1920 / width, 1080 / height));
  final renderWidth = max(64, (width * factor).floor() ~/ 64 * 64);
  // Extremely narrow windows cannot preserve aspect ratio and also satisfy
  // the 64-pixel row minimum. Keep height inside the renderer's budget.
  final renderHeight =
      (renderWidth * height / width).clamp(2, 1080).round() & ~1;
  return (renderWidth, renderHeight);
}

/// The true physical canvas size in pixels, uncapped and unrounded to any
/// grid. A CPU-rasterized pixel-art scene (Pixel City) draws its `out` pass at
/// exactly this size so the finished image maps 1:1 onto the screen's physical
/// pixels and its art pixels keep a whole-pixel width; the tier render-scale
/// budget (`TierProfile.resolveRenderSize`) does not apply to it.
(int, int) visualizerPhysicalSize(Size logicalSize, double effectiveDpr) {
  if (!logicalSize.isFinite ||
      logicalSize.isEmpty ||
      !effectiveDpr.isFinite ||
      effectiveDpr <= 0) {
    throw ArgumentError(
      'Visualizer size and density must be finite and positive',
    );
  }
  // At least 32 so a pass's `clamp(32, size)` lower bound stays valid even for
  // a sliver of a window.
  return (
    max(32, (logicalSize.width * effectiveDpr).round()),
    max(32, (logicalSize.height * effectiveDpr).round()),
  );
}
