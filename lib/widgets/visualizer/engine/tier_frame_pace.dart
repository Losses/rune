/// The frames a tier's animations draw on: the visualizer's scene and, on T0
/// and T1, the player bar's spectrum. They ask the same [TierFramePace]
/// ([shared]) with the frame's vsync time, which every ticker of a frame
/// shares, so they draw on the same frames instead of each counting from when
/// it started.
///
/// A frame draws once 0.85 of a period of the rate has passed since the last
/// frame that drew; the margin lets a refresh that lands slightly early still
/// draw. Frames change only at a refresh, so on a 60 Hz screen 20 fps draws
/// every third refresh, 30 every second and 60 every one.
class TierFramePace {
  TierFramePace();

  /// The pace the visualizer and the spectrum share.
  static final TierFramePace shared = TierFramePace();

  Duration? _frame;
  bool _due = false;
  Duration? _lastDrawn;

  /// Whether the frame at [frameTime] draws at [targetFps]. The first caller
  /// in a frame decides and every later caller in it gets the same answer.
  bool due(Duration frameTime, int targetFps) {
    if (frameTime == _frame) return _due;
    _frame = frameTime;
    final last = _lastDrawn;
    final period = Duration(microseconds: (850000 / targetFps).round());
    // A clock that went back (a test, a restarted binding) starts over.
    _due = last == null || frameTime < last || frameTime - last >= period;
    if (_due) _lastDrawn = frameTime;
    return _due;
  }
}
