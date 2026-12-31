import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/tile/utils/image_memory_manager.dart';

Future<ui.Image> _makeTestImage(int width, int height) async {
  final recorder = ui.PictureRecorder();
  ui.Canvas(recorder).drawRect(
    ui.Rect.fromLTWH(0, 0, width.toDouble(), height.toDouble()),
    ui.Paint()..color = const ui.Color(0xff336699),
  );
  final picture = recorder.endRecording();
  final image = await picture.toImage(width, height);
  picture.dispose();
  return image;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('ImageMemoryManager.prewarm', () {
    test(
      'prewarm caches with refCount 0 and deduplicates subsequent calls',
      () async {
        var decodeCalls = 0;
        final manager = ImageMemoryManager.forTesting(
          maxCacheEntries: 4,
          loader: (path, size) async {
            decodeCalls++;
            return _makeTestImage(size, size);
          },
        );

        manager.prewarm('/covers/a.jpg', 10);
        manager.prewarm('/covers/a.jpg', 10);
        await pumpEventQueue();

        expect(decodeCalls, 1);
        expect(manager.cachedCount, 1);

        // Another prewarm after caching must be a no-op.
        manager.prewarm('/covers/a.jpg', 10);
        await pumpEventQueue();
        expect(decodeCalls, 1);

        // Real widget hits memory cache immediately without another decode.
        final proxy = manager.requireProxy();
        final cached = manager.getCachedImage(ImageKey('/covers/a.jpg', 10), proxy);
        expect(cached, isNotNull);
        expect(decodeCalls, 1);
        proxy.dispose();
      },
    );

    test(
      'loadImage shares in-flight Future with active prewarm decode',
      () async {
        final gate = Completer<ui.Image>();
        var decodeCalls = 0;
        final manager = ImageMemoryManager.forTesting(
          loader: (path, size) {
            decodeCalls++;
            return gate.future;
          },
        );

        manager.prewarm('/covers/b.jpg', 12);
        final proxy = manager.requireProxy();
        final future = manager.loadImage(
          ImageKey('/covers/b.jpg', 12),
          proxy,
          priority: ImageDecodePriority.high,
        );

        expect(decodeCalls, 1);
        final img = await _makeTestImage(12, 12);
        gate.complete(img);

        final resolved = await future;
        expect(identical(resolved, img), isTrue);
        expect(decodeCalls, 1);
        proxy.dispose();
      },
    );

    test(
      'prewarmed unreferenced entries are evicted cleanly under capacity pressure',
      () async {
        final manager = ImageMemoryManager.forTesting(
          maxCacheEntries: 2,
          loader: (path, size) => _makeTestImage(size, size),
        );

        final proxy = manager.requireProxy();
        await manager.loadImage(ImageKey('/covers/pinned.jpg', 8), proxy);
        manager.prewarm('/covers/temp1.jpg', 8);
        await pumpEventQueue();
        expect(manager.cachedCount, 2);

        // Adding another prewarm evicts temp1 (refCount 0), never pinned.
        manager.prewarm('/covers/temp2.jpg', 8);
        await pumpEventQueue();
        expect(manager.cachedCount, 2);
        expect(
          manager.getCachedImage(ImageKey('/covers/pinned.jpg', 8), proxy),
          isNotNull,
        );
        expect(
          manager.getCachedImage(ImageKey('/covers/temp1.jpg', 8), proxy),
          isNull,
        );
        expect(
          manager.getCachedImage(ImageKey('/covers/temp2.jpg', 8), proxy),
          isNotNull,
        );
        proxy.dispose();
      },
    );

    test(
      'failed prewarm does not throw unhandled async error',
      () async {
        var decodeCalls = 0;
        final manager = ImageMemoryManager.forTesting(
          loader: (path, size) async {
            decodeCalls++;
            throw Exception('corrupt image');
          },
        );

        manager.prewarm('/covers/bad.jpg', 10);
        await pumpEventQueue();

        expect(decodeCalls, 1);
        expect(manager.cachedCount, 0);
      },
    );
  });
}
