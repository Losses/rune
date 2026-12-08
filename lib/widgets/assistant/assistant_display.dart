import 'dart:ui';

/// One monitor's geometry, cached so placement math never reads the platform.
///
/// Every runner reports monitors over the assistant channel in logical pixels
/// plus a scale factor (ten doubles per monitor, see [fromFlat]); the rects
/// here are those logical rects multiplied by [scale], i.e. native pixels.
/// [scale] converts the window's logical layout to native the same way.
class AssistantDisplay {
  final Rect nativeBounds;
  final Rect nativeWorkArea;
  final double scale;
  final bool primary;

  const AssistantDisplay({
    required this.nativeBounds,
    required this.nativeWorkArea,
    required this.scale,
    required this.primary,
  });

  /// Parse the runner's flat list: ten doubles per monitor, geometry and work
  /// area in logical pixels, then scale and primary.
  static List<AssistantDisplay> fromFlat(List<double> flat) {
    final displays = <AssistantDisplay>[];
    for (var i = 0; i + 10 <= flat.length; i += 10) {
      final scale = flat[i + 8];
      Rect scaled(double x, double y, double w, double h) =>
          Rect.fromLTWH(x * scale, y * scale, w * scale, h * scale);
      displays.add(
        AssistantDisplay(
          nativeBounds: scaled(flat[i], flat[i + 1], flat[i + 2], flat[i + 3]),
          nativeWorkArea: scaled(
            flat[i + 4],
            flat[i + 5],
            flat[i + 6],
            flat[i + 7],
          ),
          scale: scale,
          primary: flat[i + 9] != 0,
        ),
      );
    }
    return displays;
  }
}