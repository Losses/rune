import 'dart:math';
import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../config/animation.dart';

class StartGroupItemData {
  final String key;
  final int groupId;
  final int row;
  final int column;
  final double distance;
  final VoidCallback startAnimation;
  bool played;
  final int columns;
  final int rows;

  StartGroupItemData({
    required this.key,
    required this.groupId,
    required this.row,
    required this.column,
    required this.distance,
    required this.startAnimation,
    this.played = false,
    this.columns = 1,
    this.rows = 1,
  });
}

class StartItemRegisterResult {
  final bool skipAnimation;
  final StartGroupItemData? data;

  StartItemRegisterResult({
    required this.skipAnimation,
    required this.data,
  });
}

class StartScreenLayoutManager with ChangeNotifier {
  final Map<String, StartGroupItemData> _items = {};
  final Map<int, Size> _groupSizes = {};
  double _currentAnimationDistance = 0;
  bool _animationFinished = false;
  bool _playRequested = false;
  bool _disposed = false;
  double _pendingSpeed = 0.3;
  Timer? _animationTimer;
  Timer? _replayTimer;

  StartItemRegisterResult registerItem(
      int groupId, int row, int column, VoidCallback startAnimation,
      [String? prefix, int columns = 1, int rows = 1]) {
    if (_animationFinished) {
      return StartItemRegisterResult(skipAnimation: true, data: null);
    }

    final key = _generateKey(groupId, row, column, prefix);

    // Update group size
    _updateGroupSize(groupId, row + rows - 1, column + columns - 1);

    // Calculate distance from the top-left corner of the group
    final distance = _calculateDistance(groupId, row, column);

    // If the current animation wave has already passed this element's distance,
    // it has missed the animation and must be marked played so the timer does
    // not invoke startAnimation() later and flash it back to opacity 0.
    final skipAnimation =
        _currentAnimationDistance > distance || _animationFinished;

    _items[key] = StartGroupItemData(
        key: key,
        groupId: groupId,
        row: row,
        column: column,
        distance: distance,
        startAnimation: startAnimation,
        played: skipAnimation,
        columns: columns,
        rows: rows);

    if (_playRequested && !_animationFinished && _animationTimer == null) {
      playAnimations(_pendingSpeed);
    }

    return StartItemRegisterResult(
        skipAnimation: skipAnimation,
        data: _items[key]);
  }

  void unregisterItem(StartGroupItemData data) {
    if (_animationFinished) return;

    _items.remove(data.key);

    // Recalculate group size when an item is removed
    _recalculateGroupSize(data.groupId);
  }

  StartGroupItemData? getItem(int groupId, int row, int column) {
    final key = _generateKey(groupId, row, column);
    return _items[key];
  }

  String _generateKey(int groupId, int row, int column, [String? prefix]) {
    return '${prefix ?? "g"}$groupId-$column:$row';
  }

  void playAnimations([double speed = 0.3]) {
    if (_animationFinished) return;
    // This means the animation is already playing
    if (_animationTimer != null) return;
    // Do not mark animations finished before any items have registered;
    // remember the request so the wave starts as soon as the first item mounts.
    if (_items.isEmpty) {
      _playRequested = true;
      _pendingSpeed = speed;
      return;
    }

    _playRequested = false;

    // Increase the animation distance by speed every frame
    _animationTimer = Timer.periodic(const Duration(milliseconds: 16), (timer) {
      _currentAnimationDistance += speed;

      // Recompute maxDistance each tick so items registered while the wave is
      // in flight animate at their own distance instead of snapping in all at
      // once against a stale bound.
      double maxDistance = 0;
      for (final item in _items.values) {
        if (item.distance > maxDistance) {
          maxDistance = item.distance;
        }
      }

      // Find elements whose distance is less than _currentAnimationDistance
      // and have not played their animation yet.
      for (final item in _items.values) {
        if ((item.distance < _currentAnimationDistance ||
                _currentAnimationDistance > maxDistance) &&
            !item.played) {
          item.startAnimation();
          item.played = true;
        }
      }

      // Continue playing animations until all elements have played
      if (_currentAnimationDistance > maxDistance) {
        // Set _animationFinished to true
        _animationFinished = true;
        _animationTimer = null;
        timer.cancel();
      }
    });
  }

  /// Replays the entrance animation once [reload] is done, for the items it
  /// brings in. The list stays on screen while it reloads, so until then its
  /// items, and those built meanwhile by scrolling, stay visible. A failed
  /// reload replays nothing.
  Future<T> replayAfter<T>(Future<T> reload) async {
    final result = await reload;
    if (_disposed) return result;
    resetAnimations();
    _replayTimer = Timer(Duration(milliseconds: gridAnimationDelay), () {
      _replayTimer = null;
      if (!_disposed) {
        playAnimations();
      }
    });
    return result;
  }

  void resetAnimations() {
    _currentAnimationDistance = 0;
    _animationFinished = false;
    _playRequested = false;
    _pendingSpeed = 0.3;
    _replayTimer?.cancel();
    _replayTimer = null;
    _animationTimer?.cancel();
    _animationTimer = null;
    _items.forEach((_, item) {
      item.played = false;
    });
  }

  void _updateGroupSize(int groupId, int row, int column) {
    final currentSize = _groupSizes[groupId] ?? const Size(0, 0);
    final newWidth = max(currentSize.width, column.toDouble());
    final newHeight = max(currentSize.height, row.toDouble());
    _groupSizes[groupId] = Size(newWidth, newHeight);
  }

  void _recalculateGroupSize(int groupId) {
    double maxWidth = 0;
    double maxHeight = 0;

    _items.forEach((key, item) {
      if (item.groupId == groupId) {
        maxWidth = max(maxWidth, (item.column + item.columns - 1).toDouble());
        maxHeight = max(maxHeight, (item.row + item.rows - 1).toDouble());
      }
    });

    _groupSizes[groupId] = Size(maxWidth, maxHeight);
  }

  double _calculateDistance(int groupId, int row, int column) {
    double offsetX = 0;
    double offsetY = 0;

    _groupSizes.forEach((id, size) {
      if (id < groupId) {
        offsetX += size.width;
        offsetY += size.height;
      }
    });

    final adjustedRow = row + offsetY;
    final adjustedColumn = column + offsetX;

    return sqrt(adjustedRow * adjustedRow + adjustedColumn * adjustedColumn);
  }

  @override
  void dispose() {
    _disposed = true;
    cleanup();
    super.dispose();
  }

  void cleanup() {
    _replayTimer?.cancel();
    _replayTimer = null;
    _animationTimer?.cancel();
    _animationTimer = null;
    _playRequested = false;
    _pendingSpeed = 0.3;
    _items.clear();
    _groupSizes.clear();
  }
}
