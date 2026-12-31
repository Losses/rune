import 'dart:math';
import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';

import '../../../config/animation.dart';

class StartGroupItemData {
  final String key;
  final int groupId;
  final int row;
  final int column;
  final double distance;
  final VoidCallback startAnimation;
  final VoidCallback? resetAnimation;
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
    this.resetAnimation,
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
  static const int defaultMaxTriggersPerFrame = 4;

  final int maxTriggersPerFrame;

  StartScreenLayoutManager({
    this.maxTriggersPerFrame = defaultMaxTriggersPerFrame,
  }) : assert(maxTriggersPerFrame > 0);

  final Map<String, StartGroupItemData> _items = {};
  final Map<int, Size> _groupSizes = {};
  double _currentAnimationDistance = 0;
  double _maxDistance = 0;
  bool _animationFinished = false;
  bool _playRequested = false;
  bool _disposed = false;
  double _pendingSpeed = 0.3;
  double _animationSpeed = 0.3;
  int? _frameCallbackId;
  Duration? _lastFrameTimestamp;
  Timer? _replayTimer;
  int _replayGeneration = 0;

  StartItemRegisterResult registerItem(
      int groupId, int row, int column, VoidCallback startAnimation,
      [String? prefix,
      int columns = 1,
      int rows = 1,
      VoidCallback? resetAnimation]) {
    if (_animationFinished) {
      return StartItemRegisterResult(skipAnimation: true, data: null);
    }

    final key = _generateKey(groupId, row, column, prefix);

    // Update group size
    _updateGroupSize(groupId, row + rows - 1, column + columns - 1);

    // Calculate distance from the top-left corner of the group
    final distance = _calculateDistance(groupId, row, column);

    // If the current animation wave has already passed this element's distance,
    // it has missed the animation and must be marked played so the frame loop
    // does not invoke startAnimation() later and flash it back to opacity 0.
    final skipAnimation =
        _currentAnimationDistance > distance || _animationFinished;

    final previous = _items[key];
    _items[key] = StartGroupItemData(
        key: key,
        groupId: groupId,
        row: row,
        column: column,
        distance: distance,
        startAnimation: startAnimation,
        resetAnimation: resetAnimation,
        played: skipAnimation,
        columns: columns,
        rows: rows);

    if (distance > _maxDistance) {
      _maxDistance = distance;
    } else if (previous != null &&
        previous.distance == _maxDistance &&
        distance < previous.distance) {
      _recalculateMaxDistance();
    }

    if (_playRequested && !_animationFinished && _frameCallbackId == null) {
      playAnimations(_pendingSpeed);
    }

    return StartItemRegisterResult(
        skipAnimation: skipAnimation,
        data: _items[key]);
  }

  void unregisterItem(StartGroupItemData data) {
    if (_animationFinished) return;

    final removed = _items.remove(data.key);

    // Recalculate group size when an item is removed
    _recalculateGroupSize(data.groupId);

    if (removed != null && removed.distance == _maxDistance) {
      _recalculateMaxDistance();
    }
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
    if (_frameCallbackId != null) return;
    // Do not mark animations finished before any items have registered;
    // remember the request so the wave starts as soon as the first item mounts.
    if (_items.isEmpty) {
      _playRequested = true;
      _pendingSpeed = speed;
      return;
    }

    _playRequested = false;
    _animationSpeed = speed;
    _lastFrameTimestamp = null;
    _scheduleNextFrame();
  }

  void _scheduleNextFrame() {
    _frameCallbackId =
        SchedulerBinding.instance.scheduleFrameCallback(_onAnimationFrame);
  }

  void _onAnimationFrame(Duration timeStamp) {
    _frameCallbackId = null;
    if (_disposed || _animationFinished) return;

    final elapsedMs = _lastFrameTimestamp == null
        ? 16.0
        : (timeStamp - _lastFrameTimestamp!).inMicroseconds / 1000.0;
    _lastFrameTimestamp = timeStamp;

    // Preserve the original 16 ms tick progression rate across refresh rates.
    final step = _animationSpeed * (elapsedMs.clamp(0.0, 100.0) / 16.0);
    _currentAnimationDistance += step;

    // Collect elements whose distance is less than _currentAnimationDistance
    // (or all remaining once the wave passes _maxDistance) and wake at most
    // [maxTriggersPerFrame] per frame in monotonic distance order so a single
    // slow frame cannot avalanche-mount the whole grid at once.
    final eligible = _items.values
        .where(
          (item) =>
              !item.played &&
              (item.distance < _currentAnimationDistance ||
                  _currentAnimationDistance > _maxDistance),
        )
        .toList()
      ..sort((a, b) {
        final byDistance = a.distance.compareTo(b.distance);
        if (byDistance != 0) return byDistance;
        final byGroup = a.groupId.compareTo(b.groupId);
        if (byGroup != 0) return byGroup;
        final byColumn = a.column.compareTo(b.column);
        if (byColumn != 0) return byColumn;
        return a.row.compareTo(b.row);
      });

    final triggerCount = min(eligible.length, maxTriggersPerFrame);
    for (var i = 0; i < triggerCount; i++) {
      final item = eligible[i];
      item.played = true;
      item.startAnimation();
    }

    final hasPendingItems = _items.values.any((item) => !item.played);

    // Continue playing animations until the wave has passed _maxDistance and
    // every registered item has actually been triggered.
    if (_currentAnimationDistance > _maxDistance && !hasPendingItems) {
      _animationFinished = true;
      _lastFrameTimestamp = null;
    } else {
      _scheduleNextFrame();
    }
  }

  void _cancelAnimationFrame() {
    if (_frameCallbackId != null) {
      SchedulerBinding.instance.cancelFrameCallbackWithId(_frameCallbackId!);
      _frameCallbackId = null;
    }
    _lastFrameTimestamp = null;
  }

  void _recalculateMaxDistance() {
    double maxDistance = 0;
    for (final item in _items.values) {
      if (item.distance > maxDistance) {
        maxDistance = item.distance;
      }
    }
    _maxDistance = maxDistance;
  }

  /// Replays the entrance animation once [reload] is done, for the items it
  /// brings in. The list stays on screen while it reloads, so until then its
  /// items, and those built meanwhile by scrolling, stay visible. A failed
  /// reload replays nothing.
  Future<T> replayAfter<T>(Future<T> reload) async {
    final generation = ++_replayGeneration;
    final result = await reload;
    if (_disposed || generation != _replayGeneration) return result;
    resetAnimations();
    final afterResetGeneration = _replayGeneration;
    _replayTimer = Timer(Duration(milliseconds: gridAnimationDelay), () {
      _replayTimer = null;
      if (!_disposed && afterResetGeneration == _replayGeneration) {
        playAnimations();
      }
    });
    return result;
  }

  void resetAnimations() {
    _replayGeneration++;
    _currentAnimationDistance = 0;
    _animationFinished = false;
    _playRequested = false;
    _pendingSpeed = 0.3;
    _replayTimer?.cancel();
    _replayTimer = null;
    _cancelAnimationFrame();
    _items.forEach((_, item) {
      item.played = false;
      item.resetAnimation?.call();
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
    _replayGeneration++;
    _replayTimer?.cancel();
    _replayTimer = null;
    _cancelAnimationFrame();
    _playRequested = false;
    _pendingSpeed = 0.3;
    _maxDistance = 0;
    _items.clear();
    _groupSizes.clear();
  }
}
