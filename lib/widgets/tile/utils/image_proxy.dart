import 'dart:ui' as ui;

import 'image_memory_manager.dart';

class ImageProxy {
  final ImageMemoryManager manager;
  final Set<ImageKey> requestedImages = {};
  ImageDecodePriority _pendingPriority = ImageDecodePriority.normal;

  ImageProxy({required this.manager});

  Future<ui.Image> requestImage(String path, int size) {
    final key = ImageKey(path, size);
    requestedImages.add(key);
    return manager.loadImage(key, this, priority: _pendingPriority);
  }

  Future<ui.Image> requestImageWithPriority(
    String path,
    int size,
    ImageDecodePriority priority,
  ) {
    final previous = _pendingPriority;
    _pendingPriority = priority;
    try {
      return requestImage(path, size);
    } finally {
      _pendingPriority = previous;
    }
  }

  ui.Image? getCachedImage(String path, int size) {
    final key = ImageKey(path, size);
    // The caller keeps the returned image, so the manager must count this
    // proxy as a holder: the image may not be disposed while we hold it.
    final image = manager.getCachedImage(key, this);
    if (image != null) requestedImages.add(key);
    return image;
  }

  /// Lets go of one image the proxy requested, so that the manager may drop
  /// it, a failed load included, and a later request loads it anew.
  void release(String path, int size) {
    final key = ImageKey(path, size);
    if (requestedImages.remove(key)) manager.releaseImage(key, this);
  }

  void dispose() {
    for (var key in requestedImages) {
      manager.releaseImage(key, this);
    }
    requestedImages.clear();
  }
}
