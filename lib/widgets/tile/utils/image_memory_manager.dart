import 'dart:async';
import 'dart:collection' show Queue;
import 'dart:io' show Platform;
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:flutter/scheduler.dart' show Priority, SchedulerBinding;

import '../../../utils/empty_blank_image.dart';
import '../../../utils/load_and_resize_image.dart';

import 'image_proxy.dart';

final emptyKey = ImageKey('', 0);

/// Scheduling priority for cover image decoding in [ImageMemoryManager].
enum ImageDecodePriority {
  /// Offscreen or hidden back-face covers used for future flips.
  low,

  /// Standard decode requests.
  normal,

  /// Visible front-face covers that gate initial tile reveal.
  high,
}

/// Thrown when a queued decode task is cancelled before execution because all
/// proxies that requested it were released or disposed.
class ImageDecodeCancelledException implements Exception {
  final ImageKey key;

  ImageDecodeCancelledException(this.key);

  @override
  String toString() =>
      'ImageDecodeCancelledException(${key.path}, size: ${key.size})';
}

class _DecodeTask {
  final ImageKey key;
  final Completer<ui.Image> completer;
  ImageDecodePriority priority;
  final int sequence;
  final bool isPrewarm;

  _DecodeTask({
    required this.key,
    required this.completer,
    required this.priority,
    required this.sequence,
    this.isPrewarm = false,
  });
}

class _PrewarmBatch {
  final Object token;
  final Queue<ImageKey> pending;
  final int maxPerFrame;
  final int maxActiveForPrewarm;
  bool cancelled = false;

  _PrewarmBatch({
    required this.token,
    required this.pending,
    required this.maxPerFrame,
    required this.maxActiveForPrewarm,
  });
}

class ImageMemoryManager {
  /// Upper bound on the decoded images kept in [_syncImageCache]. Once the
  /// cache grows past this, entries no proxy holds any more are evicted
  /// (and disposed) least-recently-used first. Entries still held by a
  /// proxy stay: their holder may be painting them.
  static const int maxCacheEntries = 512;

  /// Upper bound on decoded RGBA bytes kept in [_syncImageCache].
  static int get defaultMaxCacheBytes => (Platform.isAndroid || Platform.isIOS)
      ? 64 * 1024 * 1024
      : 512 * 1024 * 1024;

  /// Upper bound on concurrent image decode operations.
  static const int defaultMaxConcurrentDecodes = 4;

  static final ImageMemoryManager _instance = ImageMemoryManager._internal();

  factory ImageMemoryManager() {
    return _instance;
  }

  ImageMemoryManager._internal()
    : _maxCacheEntries = maxCacheEntries,
      _maxCacheBytes = defaultMaxCacheBytes,
      _maxConcurrentDecodes = defaultMaxConcurrentDecodes,
      _loader = loadAndResizeImage;

  @visibleForTesting
  ImageMemoryManager.forTesting({
    int maxCacheEntries = maxCacheEntries,
    int? maxCacheBytes,
    int maxConcurrentDecodes = defaultMaxConcurrentDecodes,
    Future<ui.Image> Function(String path, int size)? loader,
  }) : _maxCacheEntries = maxCacheEntries,
       _maxCacheBytes = maxCacheBytes ?? defaultMaxCacheBytes,
       _maxConcurrentDecodes = maxConcurrentDecodes,
       _loader = loader ?? loadAndResizeImage;

  final int _maxCacheEntries;
  final int _maxCacheBytes;
  final int _maxConcurrentDecodes;
  final Future<ui.Image> Function(String path, int size) _loader;

  final Map<ImageKey, Completer<ui.Image>> _imageCache = {};
  final Map<ImageKey, ui.Image> _syncImageCache = {};
  final Map<ImageKey, Set<ImageProxy>> _proxyReference = {};
  final List<_DecodeTask> _decodeQueue = [];
  final Map<ImageKey, _DecodeTask> _queuedTasks = {};
  final Map<Object, _PrewarmBatch> _prewarmBatches = {};
  int _cachedBytes = 0;
  int _activeDecodes = 0;
  int _nextSequence = 0;
  bool _prewarmScheduled = false;
  int _prewarmIdleScheduleCount = 0;

  static int _imageBytes(ui.Image image) => image.width * image.height * 4;

  void _putSyncImage(ImageKey key, ui.Image image) {
    final previous = _syncImageCache.remove(key);
    if (previous != null) {
      _cachedBytes -= _imageBytes(previous);
    }
    _syncImageCache[key] = image;
    _cachedBytes += _imageBytes(image);
  }

  @visibleForTesting
  int get cachedCount => _syncImageCache.length;

  @visibleForTesting
  int get cachedBytes => _cachedBytes;

  @visibleForTesting
  int get queuedCount => _decodeQueue.length;

  @visibleForTesting
  int get activeDecodeCount => _activeDecodes;

  @visibleForTesting
  int get pendingPrewarmCount =>
      _prewarmBatches.values.fold(0, (sum, batch) => sum + batch.pending.length);

  @visibleForTesting
  bool get isPrewarmScheduled => _prewarmScheduled;

  @visibleForTesting
  int get prewarmIdleScheduleCount => _prewarmIdleScheduleCount;

  /// Cancels any pending idle prewarm batch associated with [token].
  /// In-flight decodes already started continue cleanly and land in cache.
  void cancelPrewarm(Object token) {
    final batch = _prewarmBatches.remove(token);
    if (batch != null) {
      batch.cancelled = true;
      batch.pending.clear();
    }
  }

  /// Schedules cover decodes to run strictly during post-frame idle slices,
  /// leaving decode slots free for live mounted tiles.
  ///
  /// Does not start any decode synchronously.
  void schedulePrewarm(
    Iterable<({String path, int size})> requests, {
    required Object token,
    int maxPerFrame = 2,
    int maxActiveForPrewarm = 2,
  }) {
    cancelPrewarm(token);
    if (maxPerFrame <= 0 || maxActiveForPrewarm <= 0) return;

    final pending = Queue<ImageKey>();
    final seen = <ImageKey>{};
    for (final request in requests) {
      if (request.path.trim().isEmpty || request.size <= 0) continue;
      final key = ImageKey(request.path, request.size);
      if (!seen.add(key)) continue;
      if (_syncImageCache.containsKey(key) || _imageCache.containsKey(key)) {
        continue;
      }
      pending.add(key);
    }
    if (pending.isEmpty) return;

    final batch = _PrewarmBatch(
      token: token,
      pending: pending,
      maxPerFrame: maxPerFrame,
      maxActiveForPrewarm: maxActiveForPrewarm,
    );
    _prewarmBatches[token] = batch;
    _schedulePrewarmAfterFrame();
  }

  bool _hasEligiblePrewarmBatch() {
    for (final batch in _prewarmBatches.values) {
      if (!batch.cancelled &&
          batch.pending.isNotEmpty &&
          _activeDecodes < batch.maxActiveForPrewarm) {
        return true;
      }
    }
    return false;
  }

  void _schedulePrewarmAfterFrame() {
    if (_prewarmScheduled || !_hasEligiblePrewarmBatch()) return;
    _prewarmScheduled = true;
    try {
      final binding = SchedulerBinding.instance;
      binding.addPostFrameCallback((_) {
        if (!_hasEligiblePrewarmBatch()) {
          _prewarmScheduled = false;
          _pruneInactivePrewarmBatches();
          return;
        }
        _prewarmIdleScheduleCount++;
        binding.scheduleTask<void>(
          _runPrewarmSlice,
          Priority.idle,
          debugLabel: 'ImageMemoryManager.prewarm',
        );
      });
      binding.scheduleFrame();
    } catch (_) {
      scheduleMicrotask(_runPrewarmSlice);
    }
  }

  void _pruneInactivePrewarmBatches() {
    _prewarmBatches.removeWhere((_, batch) => batch.cancelled || batch.pending.isEmpty);
  }

  void _runPrewarmSlice() {
    _prewarmScheduled = false;
    if (_prewarmBatches.isEmpty) return;

    final stopwatch = Stopwatch()..start();
    final batches = _prewarmBatches.values.toList(growable: false);

    for (final batch in batches) {
      if (batch.cancelled || !identical(_prewarmBatches[batch.token], batch)) {
        _prewarmBatches.remove(batch.token);
        continue;
      }
      if (batch.pending.isEmpty) {
        _prewarmBatches.remove(batch.token);
        continue;
      }
      if (stopwatch.elapsedMicroseconds >= 2000) break;

      var enqueuedThisSlice = 0;
      while (batch.pending.isNotEmpty &&
          enqueuedThisSlice < batch.maxPerFrame &&
          _activeDecodes < batch.maxActiveForPrewarm &&
          stopwatch.elapsedMicroseconds < 2000) {
        final key = batch.pending.removeFirst();
        if (_syncImageCache.containsKey(key) || _imageCache.containsKey(key)) {
          continue;
        }
        _enqueuePrewarmKey(key);
        enqueuedThisSlice++;
      }

      if (batch.pending.isEmpty) {
        _prewarmBatches.remove(batch.token);
      }
    }

    if (_hasEligiblePrewarmBatch()) {
      _schedulePrewarmAfterFrame();
    }
  }

  void _enqueuePrewarmKey(ImageKey key) {
    final completer = Completer<ui.Image>();
    _imageCache[key] = completer;
    // Ignore errors on prewarm-only futures; live callers sharing this
    // completer observe any failure directly.
    unawaited(
      completer.future.then((_) {}, onError: (Object _, StackTrace _) {}),
    );
    final task = _DecodeTask(
      key: key,
      completer: completer,
      priority: ImageDecodePriority.low,
      sequence: _nextSequence++,
      isPrewarm: true,
    );
    _decodeQueue.add(task);
    _queuedTasks[key] = task;
    _drainDecodeQueue();
  }

  void _resumeDeferredPrewarms() {
    if (_prewarmBatches.isEmpty) return;
    _pruneInactivePrewarmBatches();
    _schedulePrewarmAfterFrame();
  }

  ImageProxy requireProxy() {
    return ImageProxy(manager: this);
  }

  /// Hands out the cached image for [key] and registers [proxy] as a holder
  /// of it, so the image is not disposed while the caller may still paint
  /// it. Returns null when the key is not decoded yet.
  ui.Image? getCachedImage(ImageKey key, ImageProxy proxy) {
    if (key.path == '') {
      key = emptyKey;
    }

    final image = _syncImageCache[key];
    if (image == null) return null;
    _retain(key, proxy);
    _touchLru(key, image);
    return image;
  }

  void _touchLru(ImageKey key, ui.Image image) {
    // Refresh the LRU order: the map iterates in insertion order, so
    // re-inserting moves the key to the most-recent end.
    _syncImageCache.remove(key);
    _syncImageCache[key] = image;
  }

  void _retain(ImageKey key, ImageProxy proxy) {
    _proxyReference.putIfAbsent(key, () => {}).add(proxy);
  }

  Future<ui.Image> loadImage(
    ImageKey key,
    ImageProxy proxy, {
    ImageDecodePriority priority = ImageDecodePriority.normal,
  }) {
    if (key.path == '') {
      key = emptyKey;
    }

    _retain(key, proxy);

    final cached = _syncImageCache[key];
    if (cached != null) {
      _touchLru(key, cached);
      return Future.value(cached);
    }

    final existing = _imageCache[key];
    if (existing != null) {
      final queuedTask = _queuedTasks[key];
      if (queuedTask != null && priority.index > queuedTask.priority.index) {
        queuedTask.priority = priority;
      }
      return existing.future;
    }

    final completer = Completer<ui.Image>();
    _imageCache[key] = completer;

    if (key.path == '') {
      _loadAndCacheEmptyImage(completer);
    } else {
      final task = _DecodeTask(
        key: key,
        completer: completer,
        priority: priority,
        sequence: _nextSequence++,
      );
      _decodeQueue.add(task);
      _queuedTasks[key] = task;
      _drainDecodeQueue();
    }

    return completer.future;
  }

  Future<void> _loadAndCacheEmptyImage(Completer<ui.Image> completer) async {
    try {
      final ui.Codec codec = await ui.instantiateImageCodecFromBuffer(
        await ui.ImmutableBuffer.fromUint8List(emptyBlankImage),
      );
      final ui.FrameInfo frameInfo = await codec.getNextFrame();
      codec.dispose();
      final ui.Image emptyImage = frameInfo.image;

      _putSyncImage(emptyKey, emptyImage);
      _enforceCacheLimit();

      if (!completer.isCompleted) {
        completer.complete(emptyImage);
      }
    } catch (e, st) {
      if (identical(_imageCache[emptyKey], completer)) {
        _imageCache.remove(emptyKey);
      }
      if (!completer.isCompleted) {
        completer.completeError(e, st);
      }
    }
  }

  void _drainDecodeQueue() {
    while (_activeDecodes < _maxConcurrentDecodes && _decodeQueue.isNotEmpty) {
      var bestIndex = 0;
      var bestTask = _decodeQueue[0];
      for (var i = 1; i < _decodeQueue.length; i++) {
        final candidate = _decodeQueue[i];
        if (candidate.priority.index > bestTask.priority.index ||
            (candidate.priority == bestTask.priority &&
                candidate.sequence < bestTask.sequence)) {
          bestIndex = i;
          bestTask = candidate;
        }
      }

      _decodeQueue.removeAt(bestIndex);
      _queuedTasks.remove(bestTask.key);

      final holders = _proxyReference[bestTask.key];
      if (!bestTask.isPrewarm && (holders == null || holders.isEmpty)) {
        _cancelTask(bestTask);
        continue;
      }

      _activeDecodes++;
      _runDecodeTask(bestTask);
    }
  }

  void _cancelTask(_DecodeTask task) {
    if (identical(_imageCache[task.key], task.completer)) {
      _imageCache.remove(task.key);
    }
    _proxyReference.remove(task.key);
    if (!task.completer.isCompleted) {
      task.completer.completeError(ImageDecodeCancelledException(task.key));
    }
  }

  Future<void> _runDecodeTask(_DecodeTask task) async {
    try {
      final ui.Image resizedImage = await _loader(
        task.key.path,
        task.key.size,
      );

      _putSyncImage(task.key, resizedImage);
      _enforceCacheLimit();

      if (!task.completer.isCompleted) {
        task.completer.complete(resizedImage);
      }
    } catch (e, st) {
      if (identical(_imageCache[task.key], task.completer)) {
        _imageCache.remove(task.key);
      }
      if (!task.completer.isCompleted) {
        task.completer.completeError(e, st);
      }
    } finally {
      _activeDecodes--;
      _drainDecodeQueue();
      _resumeDeferredPrewarms();
    }
  }

  /// Evicts least-recently-used entries once [_syncImageCache] grows past
  /// [_maxCacheEntries] or [_maxCacheBytes]. Only entries no proxy references
  /// are evicted: a referenced image may still be painted by its holder, and
  /// disposing it would throw "Image has been disposed" in that holder's
  /// painter.
  void _enforceCacheLimit() {
    if (_syncImageCache.length <= _maxCacheEntries &&
        _cachedBytes <= _maxCacheBytes) {
      return;
    }
    var remainingCount = _syncImageCache.length;
    var remainingBytes = _cachedBytes;
    final toEvict = <ImageKey>[];
    for (final entry in _syncImageCache.entries) {
      if (remainingCount <= _maxCacheEntries &&
          remainingBytes <= _maxCacheBytes) {
        break;
      }
      final holders = _proxyReference[entry.key];
      if (holders != null && holders.isNotEmpty) continue;
      toEvict.add(entry.key);
      remainingCount--;
      remainingBytes -= _imageBytes(entry.value);
    }
    for (final key in toEvict) {
      _evict(key);
    }
  }

  void releaseImage(ImageKey key, ImageProxy proxy) {
    if (key.path == '') {
      key = emptyKey;
    }

    final set = _proxyReference[key];
    if (set == null) return;
    set.remove(proxy);

    if (set.isNotEmpty) return;

    // If the decode has not started yet, cancel it immediately so disposed
    // offscreen tiles do not waste decode bandwidth.
    final queuedTask = _queuedTasks.remove(key);
    if (queuedTask != null) {
      _decodeQueue.remove(queuedTask);
      _cancelTask(queuedTask);
      return;
    }

    // Decoded images stay warm in the LRU cache until capacity is exceeded.
    if (_syncImageCache.containsKey(key)) {
      _enforceCacheLimit();
      return;
    }

    // Drop unreferenced failed loads so a later request retries cleanly.
    final completer = _imageCache[key];
    if (completer == null || completer.isCompleted) {
      _imageCache.remove(key);
      _proxyReference.remove(key);
    }
  }

  /// Drops [key] from every cache and disposes its decoded image, freeing
  /// the native/GPU texture. Only call this when no proxy references [key]
  /// any more, so no painter can still hold the image.
  void _evict(ImageKey key) {
    _imageCache.remove(key);
    _proxyReference.remove(key);
    final image = _syncImageCache.remove(key);
    if (image != null) {
      _cachedBytes -= _imageBytes(image);
      image.dispose();
    }
  }
}

class ImageKey {
  final String path;
  final int size;

  ImageKey(this.path, this.size);

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is ImageKey &&
          runtimeType == other.runtimeType &&
          path == other.path &&
          size == other.size;

  @override
  int get hashCode => Object.hash(path, size);
}
