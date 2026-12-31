import 'dart:async';
import 'dart:math';
import 'dart:ui' as ui;

import 'package:clock/clock.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/scheduler.dart';

import 'constants/image_memory_manager.dart';
import 'utils/flip_grid_painter.dart';
import 'utils/hash13.dart';
import 'utils/image_memory_manager.dart';
import 'utils/image_proxy.dart';
import 'utils/tile_reveal_scope.dart';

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

  /// Returns the grid edge count used by [FastFlipCoverGrid] for [pathCount].
  static int gridCountForPathCount(int pathCount) {
    if (pathCount < 4) return 1;
    if (pathCount < 9) return 2;
    return 3;
  }

  /// Returns the exact integer decode pixel size key passed to
  /// [ImageMemoryManager] for a cell in [FastFlipCoverGrid].
  static int targetPixelSize({
    required int size,
    required int gridCount,
    required double devicePixelRatio,
  }) {
    final int cellSize = (size / gridCount).ceil();
    return cellSize * devicePixelRatio.ceil();
  }

  @override
  FastFlipCoverGridState createState() => FastFlipCoverGridState();
}

class FastFlipCoverGridState extends State<FastFlipCoverGrid>
    with SingleTickerProviderStateMixin, WidgetsBindingObserver {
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
  TileRevealController? _revealScope;
  Ticker? _ticker;
  Timer? _checkTimer;
  bool _isExecuting = false;
  bool _frontImagesReady = false;
  bool _standaloneRevealFinished = false;
  bool _tickerEnabled = true;
  bool _appHidden = false;
  int? _targetSize;
  int _loadGeneration = 0;

  static bool _isBackgroundState(AppLifecycleState? state) {
    return state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.detached;
  }

  @visibleForTesting
  bool get frontImagesReady => _frontImagesReady;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _appHidden = _isBackgroundState(WidgetsBinding.instance.lifecycleState);
    _imageProxy = widget.imageProxy ?? imageMemoryManager.requireProxy();
    _initializeGrid();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    final hidden = _isBackgroundState(state);
    if (hidden == _appHidden) return;
    _appHidden = hidden;
    if (hidden) {
      _checkTimer?.cancel();
      _checkTimer = null;
      _ticker?.stop();
    } else if (_checkTimer == null &&
        _tickerEnabled &&
        _frontImagesReady &&
        !_isExecuting &&
        widget.paths.length > 1) {
      _startCheckTimer();
    }
  }

  void _startCheckTimer({Duration minDelay = Duration.zero}) {
    _checkTimer?.cancel();
    _checkTimer = null;
    if (widget.paths.length > 1 && _frontImagesReady) {
      if (!_tickerEnabled || _appHidden || (_ticker?.muted ?? false)) {
        return;
      }
      final elapsed = clock.now().difference(_lastFlipTime);
      final remaining = const Duration(seconds: flipInterval) - elapsed;
      final delay = remaining > minDelay ? remaining : minDelay;
      _checkTimer = Timer(delay, () {
        _checkTimer = null;
        if (!mounted) return;
        // A grid under another page (its ticker muted by TickerMode) turns
        // nothing: its turns would draw nowhere, and the covers it loads for
        // them would still ask for frames.
        if (!_tickerEnabled || _appHidden || (_ticker?.muted ?? false)) {
          return;
        }
        if (_frontImagesReady && !_isExecuting) {
          _check();
        } else {
          _startCheckTimer(minDelay: const Duration(seconds: 1));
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
    final newScope = TileRevealScope.maybeOf(context);
    if (!identical(_revealScope, newScope)) {
      _revealScope?.clearContentGate();
      _revealScope = newScope;
    }
    _tickerEnabled = TickerMode.valuesOf(context).enabled;
    pixelRatio = MediaQuery.devicePixelRatioOf(context);
    _updateTargetSize();
    if (!_tickerEnabled) {
      _checkTimer?.cancel();
      _checkTimer = null;
    } else if (_checkTimer == null &&
        _frontImagesReady &&
        !_isExecuting &&
        widget.paths.length > 1) {
      _startCheckTimer();
    }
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
      _checkTimer?.cancel();
      _checkTimer = null;
      _initializeGrid();
      _targetSize = null;
      _updateTargetSize();
    } else if (oldWidget.size != widget.size) {
      _updateTargetSize();
    }
  }

  void _updateTargetSize() {
    final targetSize = FastFlipCoverGrid.targetPixelSize(
      size: widget.size,
      gridCount: _gridCount,
      devicePixelRatio: pixelRatio,
    );

    if (_targetSize != targetSize) {
      _targetSize = targetSize;
      _loadGeneration++;
      _imageCache.clear();

      final cellCount = _gridCount * _gridCount;
      var allVisibleCached = true;
      for (int k = 0; k < cellCount; k++) {
        final path = _rotates[k] >= pi / 2 ? _frontPaths[k] : _backPaths[k];
        final cached = _imageProxy.getCachedImage(path, targetSize);
        if (cached != null) {
          _imageCache[path] = cached;
          _images[k] = cached;
        } else if (_images[k] == null) {
          allVisibleCached = false;
        }
      }

      if (allVisibleCached) {
        _frontImagesReady = true;
        _standaloneRevealFinished = true;
        _revealScope?.setContentReady(true);
        _startCheckTimer();
      } else {
        _frontImagesReady = false;
        _standaloneRevealFinished = false;
        _checkTimer?.cancel();
        _checkTimer = null;
        _revealScope?.setContentReady(false);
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
    WidgetsBinding.instance.removeObserver(this);
    _revealScope?.clearContentGate();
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

  int _determineGridSize() =>
      FastFlipCoverGrid.gridCountForPathCount(widget.paths.length);

  void _onTick(Duration elapsed) {
    _updateParameters();
  }

  void _check() {
    if (clock.now().difference(_lastFlipTime) >=
        const Duration(seconds: flipInterval)) {
      _isExecuting = true;
      _lastFlipTime = clock.now();
      _prepareFlip();
      _updateCache().then((_) {
        _isExecuting = false;
        if (mounted) {
          _startCheckTimer();
        }
      });
    } else {
      _startCheckTimer(minDelay: const Duration(seconds: 1));
    }
  }

  Set<String> _visibleFacePaths() {
    final cellCount = _gridCount * _gridCount;
    return {
      for (int k = 0; k < cellCount; k++)
        _rotates[k] >= pi / 2 ? _frontPaths[k] : _backPaths[k],
    };
  }

  Set<String> _hiddenFacePaths(Set<String> visiblePaths) {
    final cellCount = _gridCount * _gridCount;
    return {
      for (int k = 0; k < cellCount; k++)
        _rotates[k] >= pi / 2 ? _backPaths[k] : _frontPaths[k],
    }..removeAll(visiblePaths);
  }

  Future<void> _updateCache() async {
    final targetSize = _targetSize;
    if (targetSize == null) return;

    final generation = _loadGeneration;
    final visiblePaths = _visibleFacePaths();
    final hiddenPaths = _hiddenFacePaths(visiblePaths);
    final currentPaths = {...visiblePaths, ...hiddenPaths};

    _imageCache.keys
        .where((key) => !currentPaths.contains(key))
        .toList()
        .forEach(_imageCache.remove);

    final visibleToLoad = visiblePaths
        .where((path) => !_imageCache.containsKey(path))
        .toList();
    final hiddenToLoad = hiddenPaths
        .where((path) => !_imageCache.containsKey(path))
        .toList();

    // Decode visible front-face images at high priority first, then notify
    // readiness and rebuild once as a batch instead of per individual image.
    if (visibleToLoad.isNotEmpty) {
      final results = await Future.wait(
        visibleToLoad.map(
          (path) => _loadImageEntry(
            path,
            targetSize,
            ImageDecodePriority.high,
            generation,
          ),
        ),
      );
      if (!mounted || generation != _loadGeneration) return;

      var anyVisibleChanged = false;
      for (final entry in results) {
        if (entry == null) continue;
        _imageCache[entry.$1] = entry.$2;
      }

      final cellCount = _gridCount * _gridCount;
      for (int k = 0; k < cellCount; k++) {
        final currentPath = (_rotates[k] >= pi / 2)
            ? _frontPaths[k]
            : _backPaths[k];
        final image = _imageCache[currentPath];
        if (image != null && !identical(_images[k], image)) {
          _images[k] = image;
          anyVisibleChanged = true;
        }
      }

      final becameReady = !_frontImagesReady;
      if (becameReady) {
        _frontImagesReady = true;
        _lastFlipTime = clock.now();
        _revealScope?.setContentReady(true);
        _startCheckTimer();
      }

      if (anyVisibleChanged || becameReady) {
        setState(() {});
      }
    } else if (!_frontImagesReady) {
      _frontImagesReady = true;
      _lastFlipTime = clock.now();
      _revealScope?.setContentReady(true);
      _startCheckTimer();
      if (mounted) {
        setState(() {});
      }
    }

    // Queue hidden flip-back covers at lower priority so they never contend
    // with visible front-face covers on scrolling tiles.
    if (hiddenToLoad.isNotEmpty) {
      final results = await Future.wait(
        hiddenToLoad.map(
          (path) => _loadImageEntry(
            path,
            targetSize,
            ImageDecodePriority.low,
            generation,
          ),
        ),
      );
      if (!mounted || generation != _loadGeneration) return;

      var anyVisibleChanged = false;
      for (final entry in results) {
        if (entry == null) continue;
        _imageCache[entry.$1] = entry.$2;
      }

      final cellCount = _gridCount * _gridCount;
      for (int k = 0; k < cellCount; k++) {
        final currentPath = (_rotates[k] >= pi / 2)
            ? _frontPaths[k]
            : _backPaths[k];
        final image = _imageCache[currentPath];
        if (image != null && !identical(_images[k], image)) {
          _images[k] = image;
          anyVisibleChanged = true;
        }
      }

      if (anyVisibleChanged) {
        setState(() {});
      }
    }
  }

  Future<(String, ui.Image)?> _loadImageEntry(
    String path,
    int targetSize,
    ImageDecodePriority priority,
    int generation,
  ) async {
    final ui.Image resizedImage;
    try {
      resizedImage = await _imageProxy.requestImageWithPriority(
        path,
        targetSize,
        priority,
      );
    } on Object catch (_) {
      // The manager keeps a failed load until nothing holds it.
      _imageProxy.release(path, targetSize);
      return null;
    }
    if (!mounted || generation != _loadGeneration) return null;
    return (path, resizedImage);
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
    final grid = RepaintBoundary(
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

    // When wrapped in a ManagedStartScreenItem or ManagedTurntileScreenItem,
    // the ancestor scope owns the single coordinated fade-in.
    if (_revealScope != null) {
      return grid;
    }

    // Standalone warm-cache or settled grids skip the AnimatedOpacity layer.
    if (_frontImagesReady && _standaloneRevealFinished) {
      return grid;
    }

    return AnimatedOpacity(
      opacity: _frontImagesReady ? 1.0 : 0.0,
      duration: const Duration(milliseconds: 200),
      curve: Curves.easeOut,
      onEnd: () {
        if (mounted && _frontImagesReady && !_standaloneRevealFinished) {
          setState(() {
            _standaloneRevealFinished = true;
          });
        }
      },
      child: grid,
    );
  }
}
