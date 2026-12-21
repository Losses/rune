import 'dart:ui' show Rect;

/// Occupied screen space for a single map frame. Most views need only a
/// handful of rectangles. On long routes, look up nearby markers and labels
/// in 64-pixel cells instead of scanning the whole route for each candidate.
class CosmosLabelBounds {
  static const _cell = 64.0;
  final _fixed = <Rect>[];
  final _cells = <(int, int), List<Rect>>{};
  bool _indexed = false;

  /// Begin another frame, reusing the previous frame's cell storage.
  void clear() {
    _fixed.clear();
    if (_indexed) {
      for (final cell in _cells.values) {
        cell.clear();
      }
      _indexed = false;
    }
  }

  /// Reserve a marker, the HUD, or an accepted label.
  void add(Rect box) {
    // Keep wide HUD elements out of the grid. Most routes can use just
    // this short list, without allocating any cells.
    if (_fixed.length < 12 || box.longestSide > 2 * _cell) {
      _fixed.add(box);
      return;
    }
    _indexed = true;
    final left = (box.left / _cell).floor(),
        right = (box.right / _cell).floor();
    final bottom = (box.bottom / _cell).floor();
    for (var y = (box.top / _cell).floor(); y <= bottom; y++) {
      for (var x = left; x <= right; x++) {
        (_cells[(x, y)] ??= []).add(box);
      }
    }
  }

  /// Preserve exact overlap tests, including labels on cell boundaries.
  bool overlaps(Rect box) {
    for (final other in _fixed) {
      if (box.overlaps(other)) return true;
    }
    if (!_indexed) return false;
    final left = (box.left / _cell).floor(),
        right = (box.right / _cell).floor();
    final bottom = (box.bottom / _cell).floor();
    for (var y = (box.top / _cell).floor(); y <= bottom; y++) {
      for (var x = left; x <= right; x++) {
        final cell = _cells[(x, y)];
        if (cell == null) continue;
        for (final other in cell) {
          if (box.overlaps(other)) return true;
        }
      }
    }
    return false;
  }
}
