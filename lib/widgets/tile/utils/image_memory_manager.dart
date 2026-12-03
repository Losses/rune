import 'dart:ui' as ui;
import 'dart:async';

import '../../../utils/empty_blank_image.dart';
import '../../../utils/load_and_resize_image.dart';

import 'image_proxy.dart';

final emptyKey = ImageKey('', 0);

class ImageMemoryManager {
  /// Upper bound on the decoded images kept in [_syncImageCache]. Once the
  /// cache grows past this, entries no proxy holds any more are evicted
  /// (and disposed) least-recently-used first. Entries still held by a
  /// proxy stay: their holder may be painting them.
  static const int maxCacheEntries = 120;

  static final ImageMemoryManager _instance = ImageMemoryManager._internal();

  factory ImageMemoryManager() {
    return _instance;
  }

  ImageMemoryManager._internal();

  final Map<ImageKey, Completer<ui.Image>> _imageCache = {};
  final Map<ImageKey, ui.Image> _syncImageCache = {};
  final Map<ImageKey, Set<ImageProxy>> _proxyReference = {};
  Timer? _cleanupTimer;

  ImageProxy requireProxy() {
    final proxy = ImageProxy(manager: this);
    return proxy;
  }

  /// Hands out the cached image for [key] and registers [proxy] as a holder
  /// of it, so the image is not disposed while the caller may still paint
  /// it. Returns null when the key is not decoded yet.
  ui.Image? getCachedImage(ImageKey key, ImageProxy proxy) {
    final image = _syncImageCache[key];
    if (image == null) return null;
    _retain(key, proxy);
    // Refresh the LRU order: the entry was just used. The map iterates in
    // insertion order, so re-inserting moves the key to the most-recent end.
    _syncImageCache.remove(key);
    _syncImageCache[key] = image;
    return image;
  }

  void _retain(ImageKey key, ImageProxy proxy) {
    _proxyReference.putIfAbsent(key, () => {}).add(proxy);
  }

  Future<ui.Image> loadImage(ImageKey key, ImageProxy proxy) {
    if (key.path == '') {
      key = emptyKey;
    }

    _retain(key, proxy);

    if (_imageCache.containsKey(key)) {
      return _imageCache[key]!.future;
    } else {
      final completer = Completer<ui.Image>();
      _imageCache[key] = completer;

      if (key.path == '') {
        _loadAndCacheEmptyImage(completer);
      } else {
        _loadAndCacheImage(key, completer);
      }

      return completer.future;
    }
  }

  Future<void> _loadAndCacheEmptyImage(
    Completer<ui.Image> completer,
  ) async {
    final ui.Codec codec = await ui.instantiateImageCodecFromBuffer(
      await ui.ImmutableBuffer.fromUint8List(emptyBlankImage),
    );

    final ui.FrameInfo frameInfo = await codec.getNextFrame();
    final ui.Image emptylImage = frameInfo.image;

    _syncImageCache[emptyKey] = emptylImage;
    _enforceCacheLimit();

    completer.complete(emptylImage);
  }

  Future<void> _loadAndCacheImage(
    ImageKey key,
    Completer<ui.Image> completer,
  ) async {
    try {
      final ui.Image resizedImage =
          await loadAndResizeImage(key.path, key.size);

      _syncImageCache[key] = resizedImage;
      _enforceCacheLimit();

      completer.complete(resizedImage);
    } catch (e) {
      completer.completeError(e);
    }
  }

  /// Evicts least-recently-used entries once [_syncImageCache] grows past
  /// [maxCacheEntries]. Only entries no proxy references are evicted: a
  /// referenced image may still be painted by its holder, and disposing it
  /// would throw "Image has been disposed" in that holder's painter.
  void _enforceCacheLimit() {
    if (_syncImageCache.length <= maxCacheEntries) return;
    for (final key in _syncImageCache.keys.toList()) {
      if (_syncImageCache.length <= maxCacheEntries) break;
      final holders = _proxyReference[key];
      if (holders != null && holders.isNotEmpty) continue;
      _evict(key);
    }
  }

  void releaseImage(ImageKey key, ImageProxy proxy) {
    if (!_proxyReference.containsKey(key)) return;

    final set = _proxyReference[key];
    if (set == null) return;
    set.remove(proxy);

    if (set.isEmpty) {
      _throttleCleanup();
    }
  }

  void _throttleCleanup() {
    if (_cleanupTimer?.isActive ?? false) return;

    _cleanupTimer = Timer(const Duration(milliseconds: 200), _cleanupCache);
  }

  void _cleanupCache() {
    // Create a list of keys to remove
    final Set<ImageKey> keysToRemove = {};

    // Iterate over each key-value pair in _proxyReference
    _proxyReference.forEach((key, set) {
      if (set.isEmpty) {
        keysToRemove.add(key); // Add the key to the list if the set is empty
      }
    });

    // After iteration, evict the empty keys from the caches
    for (final key in keysToRemove) {
      _evict(key);
    }
  }

  /// Drops [key] from every cache and disposes its decoded image, freeing
  /// the native/GPU texture. Only call this when no proxy references [key]
  /// any more, so no painter can still hold the image.
  void _evict(ImageKey key) {
    _imageCache.remove(key);
    _proxyReference.remove(key);
    _syncImageCache.remove(key)?.dispose();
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
  int get hashCode => path.hashCode ^ size.hashCode;
}
