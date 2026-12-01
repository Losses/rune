import 'dart:math';
import 'dart:async';
import 'dart:ui' as ui;

import 'package:clock/clock.dart';
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/scheduler.dart';
import 'package:fluent_ui/fluent_ui.dart';

import 'utils/hash13.dart';
import 'utils/image_proxy.dart';
import 'utils/flip_grid_painter.dart';
import 'constants/image_memory_manager.dart';

const flipInterval = 8;

/// A cover of [paths] that is not in [inUse], picked by [r] between 0 and 1,
/// or null when every cover is in use.
@visibleForTesting
String? freeCover(List<String> paths, Set<String> inUse, double r) {
  final free = [
    for (final path in paths)
      if (!inUse.contains(path)) path,
  ];
  if (free.isEmpty) return null;
  return free[(free.length * r).floor().clamp(0, free.length - 1)];
}

class FastFlipCoverGrid extends StatefulWidget {
  final List<String> paths;
  final int speed;
  final int size;
  final String name;
  final List<Color> colors;
  @visibleForTesting
  final ImageProxy? imageProxy;

  const FastFlipCoverGrid({
    super.key,
    required this.paths,
    required this.size,
    required this.name,
    required this.colors,
    this.speed = 500,
    this.imageProxy,
  });

  @override
  FastFlipCoverGridState createState() => FastFlipCoverGridState();
}

class FastFlipCoverGridState extends State<FastFlipCoverGrid>
    with SingleTickerProviderStateMixin {
  late int _gridCount;
  late DateTime _lastFlipTime;
  late List<String> _frontPaths;
  late List<String> _backPaths;
  late List<Color> _frontColors;
  late List<Color> _backColors;
  late List<bool> _isFront;
  late List<bool> _isFlipping;
  late List<DateTime?> _flipStartTimes;
  late List<double> _rotates;
  late List<ui.Image?> _images;
  late List<Color> _colors;
  final Map<String, ui.Image> _imageCache = {};
  late final ImageProxy _imageProxy;
  Ticker? _ticker;
  Timer? _checkTimer;
  bool _isExecuting = false;
  int? _targetSize;
  int _loadGeneration = 0;

  @override
  void initState() {
    super.initState();
    _imageProxy = widget.imageProxy ?? imageMemoryManager.requireProxy();
    _initializeGrid();
    _startCheckTimer();
  }

  void _startCheckTimer() {
    _checkTimer?.cancel();
    _checkTimer = null;
    if (widget.paths.length > 1) {
      _checkTimer = Timer.periodic(const Duration(seconds: 1), (timer) {
        if (!mounted) {
          timer.cancel();
          return;
        }
        // A grid under another page (its ticker muted by TickerMode) turns
        // nothing: its turns would draw nowhere, and the covers it loads for
        // them would still ask for frames.
        if (!_isExecuting && !(_ticker?.muted ?? false)) {
          _check();
        }
      });
    }
  }

  int i = 0;

  double rand(double x) {
    i += 1;
    return hash13(
      x + i,
      (clock.now().millisecondsSinceEpoch / 100000).floor().toDouble(),
      widget.name.hashCode.toDouble(),
    );
  }

  late double pixelRatio;
  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    pixelRatio = MediaQuery.devicePixelRatioOf(context);
    _updateTargetSize();
  }

  bool _sameCoverMultiset(List<String> a, List<String> b) {
    if (a.length != b.length) return false;
    if (listEquals(a, b)) return true;
    return listEquals([...a]..sort(), [...b]..sort());
  }

  @override
  void didUpdateWidget(covariant FastFlipCoverGrid oldWidget) {
    super.didUpdateWidget(oldWidget);
    // A list kept on screen while it reloads can give this grid another
    // collection's covers, so the tiles, their images and the flip timer
    // follow the current paths. Ignore order-only changes from unordered maps
    // so tiles do not jump or blank out on background cover refreshes, while
    // still reacting when duplicate counts change (e.g. empty cover slots).
    if (!_sameCoverMultiset(oldWidget.paths, widget.paths)) {
      _ticker?.stop();
      _initializeGrid();
      _targetSize = null;
      _updateTargetSize();
      _startCheckTimer();
    } else if (oldWidget.size != widget.size) {
      _updateTargetSize();
    }
  }

  void _updateTargetSize() {
    final int size = (widget.size / _gridCount).ceil();
    final targetSize = size * pixelRatio.ceil();

    if (_targetSize != targetSize) {
      _targetSize = targetSize;
      _loadGeneration++;
      _imageCache.clear();
      for (int k = 0; k < _gridCount * _gridCount; k++) {
        final path = _rotates[k] >= pi / 2 ? _frontPaths[k] : _backPaths[k];
        _images[k] = _imageProxy.getCachedImage(path, targetSize) ?? _images[k];
      }
      _updateCache();
    }
    // From createTicker, so that TickerMode mutes it under another page: a
    // Ticker of its own turned the covers of every grid on the pages below
    // the cover wall every 8 s, 30 frames that drew nothing behind the
    // visualizer.
    _ticker ??= createTicker(_onTick);
  }

  @override
  void dispose() {
    _ticker?.dispose();
    _checkTimer?.cancel();
    _imageCache.clear();
    _imageProxy.dispose();
    super.dispose();
  }

  int _compareRandom0(String a, String b) {
    return rand(a.hashCode / b.hashCode) > 0.5 ? 1 : -1;
  }

  int _compareRandom1(String a, String b) {
    return rand(a.hashCode / b.hashCode + 1) > 0.5 ? 1 : -1;
  }

  List<Color> randomColorList() {
    return List.generate(_gridCount * _gridCount, (index) {
      return pickRandom(widget.colors, index);
    });
  }

  void _initializeGrid() {
    _lastFlipTime = clock.now();
    _gridCount = _determineGridSize();
    _frontPaths = List.from(widget.paths);
    _backPaths = List.from(widget.paths);
    _frontPaths.sort(_compareRandom0);
    _backPaths.sort(_compareRandom1);
    _frontColors = randomColorList();
    _backColors = randomColorList();
    _isFront = List.filled(_gridCount * _gridCount, false);
    _isFlipping = List.filled(_gridCount * _gridCount, false);
    _flipStartTimes = List.filled(_gridCount * _gridCount, null);
    _rotates = List.filled(_gridCount * _gridCount, 0.0);
    _images = List.filled(_gridCount * _gridCount, null);
    _colors = List.from(_backColors);
  }

  int _determineGridSize() {
    if (widget.paths.length < 4) return 1;
    if (widget.paths.length < 9) return 2;
    return 3;
  }

  void _onTick(Duration elapsed) {
    _updateParameters();
  }

  void _check() {
    if (clock.now().difference(_lastFlipTime).inSeconds >= flipInterval) {
      _isExecuting = true;
      _lastFlipTime = clock.now();
      _prepareFlip();
      _updateCache().then((_) {
        _isExecuting = false;
      });
    }
  }

  Future<void> _updateCache() async {
    final Set<String> currentPaths = {
      ..._frontPaths.take(_gridCount * _gridCount),
      ..._backPaths.take(_gridCount * _gridCount),
    };

    _imageCache.keys
        .where((key) => !currentPaths.contains(key))
        .toList()
        .forEach(_imageCache.remove);

    final List<String> pathsToLoad = currentPaths
        .where((path) => !_imageCache.containsKey(path))
        .toList();

    await Future.wait(pathsToLoad.map((path) => _loadAndCacheImage(path)));
  }

  Future<void> _loadAndCacheImage(String path) async {
    final int size = (widget.size / _gridCount).ceil();
    final targetSize = size * pixelRatio.ceil();

    final generation = _loadGeneration;
    final ui.Image resizedImage;
    try {
      resizedImage = await _imageProxy.requestImage(path, targetSize);
    } on Object catch (_) {
      // The manager keeps a failed load until nothing holds it.
      _imageProxy.release(path, targetSize);
      return;
    }
    if (!mounted || generation != _loadGeneration) return;
    _imageCache[path] = resizedImage;

    for (int k = 0; k < _gridCount * _gridCount; k++) {
      final currentPath = (_rotates[k] >= pi / 2)
          ? _frontPaths[k]
          : _backPaths[k];
      if (currentPath == path) {
        _images[k] = resizedImage;
      }
    }

    setState(() {});
  }

  /// Puts a cover that no cell shows, and no cell before [index] turns to in
  /// this round, on the face the cell at [index] turns to. A cell at rest
  /// shows its back path and turns to its front one. Returns false when every
  /// cover is in use, and the cell then stays as it is.
  bool _stageFlipGridData(int index) {
    final inUse = {
      ..._backPaths.take(_gridCount * _gridCount),
      for (int k = 0; k < index; k++)
        if (_isFlipping[k]) _frontPaths[k],
    };
    final next = freeCover(widget.paths, inUse, rand(index.toDouble()));
    if (next == null) return false;
    _frontPaths[index] = next;
    return true;
  }

  void _prepareFlip() {
    bool isGoingToFlip = false;
    for (int k = 0; k < _gridCount * _gridCount; k++) {
      if (rand(k.toDouble()) > 0.64 && _stageFlipGridData(k)) {
        _isFlipping[k] = true;
        _flipStartTimes[k] = clock.now();
        isGoingToFlip = true;
      } else {
        _isFlipping[k] = false;
        _flipStartTimes[k] = null;
      }
    }
    if (isGoingToFlip && !(_ticker?.isActive ?? false)) {
      _ticker?.start();
    }
  }

  T pickRandom<T>(List<T> x, int k) {
    return x[(x.length * rand(k.toDouble())).floor()];
  }

  void _updateParameters() {
    bool needsUpdate = false;
    for (int k = 0; k < _gridCount * _gridCount; k++) {
      if (_isFlipping[k] && _flipStartTimes[k] != null) {
        final elapsedTime = clock
            .now()
            .difference(_flipStartTimes[k]!)
            .inMilliseconds;
        _rotates[k] = (elapsedTime / widget.speed) * pi;
        if (_rotates[k] > pi) {
          _rotates[k] = 0;
          _isFlipping[k] = false;
          _flipStartTimes[k] = null;
          _isFront[k] = !_isFront[k];

          final x = _frontPaths[k];
          _frontPaths[k] = _backPaths[k];
          _backPaths[k] = x;

          final y = _frontColors[k];
          _frontColors[k] = _backColors[k];
          _backColors[k] = y;
        }
        needsUpdate = true;
      } else {
        _rotates[k] = 0;
      }

      _images[k] =
          _imageCache[(_rotates[k] >= pi / 2)
              ? _frontPaths[k]
              : _backPaths[k]] ??
          _images[k];

      _colors[k] = (_rotates[k] >= pi / 2) ? _frontColors[k] : _backColors[k];
    }

    if (needsUpdate) {
      if (!mounted) return;
      setState(() {});
    } else {
      if (_ticker?.isActive ?? false) {
        _ticker?.stop();
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return RepaintBoundary(
      child: CustomPaint(
        painter: FlipGridPainter(
          _images,
          gridCount: _gridCount,
          rotates: _rotates,
          fallbackColors: _colors,
        ),
        // Set the size to fill the available space
        size: Size.infinite,
      ),
    );
  }
}
