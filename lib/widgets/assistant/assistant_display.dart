import 'dart:ui';

/// How the runner's monitor rects relate across monitors.
enum AssistantDesktopSpace {
  /// One shared logical space for every monitor (macOS points, GDK app
  /// pixels): rects are used as reported and the window is its layout size
  /// everywhere.
  logical,

  /// Each monitor reports physical pixels / its own scale; multiplying back by
  /// that scale yields one shared physical space (Windows).
  physical,
}

/// One monitor's geometry, cached so placement math never reads the platform.
///
/// Every runner reports monitors over the assistant channel as ten doubles per
/// monitor (see [fromFlat]). How those rects combine depends on the runner's
/// [AssistantDesktopSpace]; [bounds] and [workArea] are always in one shared
/// space of "desktop units", and [unitScale] converts the window's logical
/// layout into those units.
class AssistantDisplay {
  /// The monitor's full rect, in desktop units.
  final Rect bounds;

  /// The part of [bounds] free of docks and menu bars, in desktop units.
  final Rect workArea;

  /// Desktop units per logical pixel: 1 in the logical space, the monitor's
  /// scale in the physical space.
  final double unitScale;

  /// The scale the runner reported, for reference only.
  final double backingScale;

  /// Whether this is the primary monitor.
  final bool primary;

  /// A monitor with the given geometry, scales and primary flag.
  const AssistantDisplay({
    required this.bounds,
    required this.workArea,
    required this.unitScale,
    required this.backingScale,
    required this.primary,
  });

  /// Parse the runner's flat list: ten doubles per monitor, geometry and work
  /// area, then scale and primary.
  static List<AssistantDisplay> fromFlat(
    List<double> flat, {
    required AssistantDesktopSpace space,
  }) {
    final displays = <AssistantDisplay>[];
    for (var i = 0; i + 10 <= flat.length; i += 10) {
      final backing = flat[i + 8];
      final unit = space == AssistantDesktopSpace.physical ? backing : 1.0;
      Rect scaled(double x, double y, double w, double h) =>
          Rect.fromLTWH(x * unit, y * unit, w * unit, h * unit);
      displays.add(
        AssistantDisplay(
          bounds: scaled(flat[i], flat[i + 1], flat[i + 2], flat[i + 3]),
          workArea: scaled(flat[i + 4], flat[i + 5], flat[i + 6], flat[i + 7]),
          unitScale: unit,
          backingScale: backing,
          primary: flat[i + 9] != 0,
        ),
      );
    }
    return displays;
  }
}
