import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/collection_item.dart';
import 'package:rune/widgets/tile/fast_flip_cover_grid.dart';
import 'package:rune/widgets/tile/flip_tile.dart';
import 'package:rune/widgets/tile/utils/image_memory_manager.dart';

Future<ui.Image> _makeTestImage(int width, int height) async {
  final recorder = ui.PictureRecorder();
  final canvas = ui.Canvas(recorder);
  canvas.drawRect(
    ui.Rect.fromLTWH(0, 0, width.toDouble(), height.toDouble()),
    ui.Paint()..color = const ui.Color(0xFF336699),
  );
  final picture = recorder.endRecording();
  final image = await picture.toImage(width, height);
  picture.dispose();
  return image;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('defers prewarm decodes until post-frame idle slice', (
    tester,
  ) async {
    final started = <String>[];
    final completers = <String, Completer<ui.Image>>{};
    final manager = ImageMemoryManager.forTesting(
      maxConcurrentDecodes: 4,
      loader: (path, size) {
        final key = '$path@$size';
        started.add(key);
        return (completers[key] = Completer<ui.Image>()).future;
      },
    );
    final token = Object();

    manager.schedulePrewarm(
      [
        (path: 'a.jpg', size: 120),
        (path: 'b.jpg', size: 120),
        (path: 'c.jpg', size: 120),
      ],
      token: token,
      maxPerFrame: 2,
      maxActiveForPrewarm: 2,
    );

    // Zero synchronous decodes on schedulePrewarm.
    expect(started, isEmpty);
    expect(manager.activeDecodeCount, 0);
    expect(manager.pendingPrewarmCount, 3);

    await tester.pump();
    await tester.idle();

    // Respects maxPerFrame (2) and the 2 ms idle-slice budget (may yield
    // after 1 item under heavy host load).
    expect(started, isNotEmpty);
    expect(started.length, lessThanOrEqualTo(2));
    expect(started, ['a.jpg@120', 'b.jpg@120'].take(started.length).toList());
    expect(manager.pendingPrewarmCount, 3 - started.length);

    manager.cancelPrewarm(token);
    for (final completer in completers.values) {
      completer.complete(await _makeTestImage(10, 10));
    }
    await tester.pump();
  });

  testWidgets('respects maxPerFrame and maxActiveForPrewarm slot reservation', (
    tester,
  ) async {
    final started = <String>[];
    final completers = <String, Completer<ui.Image>>{};
    final manager = ImageMemoryManager.forTesting(
      maxConcurrentDecodes: 4,
      loader: (path, size) {
        final key = '$path@$size';
        started.add(key);
        return (completers[key] = Completer<ui.Image>()).future;
      },
    );
    final liveProxy = manager.requireProxy();
    final token = Object();

    // Occupy 2 of 4 slots with live decodes.
    unawaited(
      manager.loadImage(
        ImageKey('live1.jpg', 120),
        liveProxy,
        priority: ImageDecodePriority.high,
      ),
    );
    unawaited(
      manager.loadImage(
        ImageKey('live2.jpg', 120),
        liveProxy,
        priority: ImageDecodePriority.high,
      ),
    );
    expect(manager.activeDecodeCount, 2);

    manager.schedulePrewarm(
      [(path: 'pre1.jpg', size: 120), (path: 'pre2.jpg', size: 120)],
      token: token,
      maxPerFrame: 2,
      maxActiveForPrewarm: 2,
    );

    await tester.pump();
    await tester.idle();

    // Prewarm must wait because activeDecodes (2) >= maxActiveForPrewarm (2).
    expect(started, ['live1.jpg@120', 'live2.jpg@120']);
    expect(manager.pendingPrewarmCount, 2);

    // Free one live slot; flush the completion microtask so
    // _resumeDeferredPrewarms schedules the next idle slice.
    completers['live1.jpg@120']!.complete(await _makeTestImage(8, 8));
    await tester.pump();
    await tester.pump();
    await tester.idle();

    expect(started, ['live1.jpg@120', 'live2.jpg@120', 'pre1.jpg@120']);
    expect(manager.activeDecodeCount, 2);
    expect(manager.pendingPrewarmCount, 1);

    // Free another slot; second prewarm starts.
    completers['live2.jpg@120']!.complete(await _makeTestImage(8, 8));
    await tester.pump();
    await tester.pump();
    await tester.idle();

    expect(started, [
      'live1.jpg@120',
      'live2.jpg@120',
      'pre1.jpg@120',
      'pre2.jpg@120',
    ]);
    expect(manager.pendingPrewarmCount, 0);

    for (final entry in completers.entries) {
      if (!entry.value.isCompleted) {
        entry.value.complete(await _makeTestImage(8, 8));
      }
    }
    liveProxy.dispose();
    await tester.pump();
  });

  testWidgets('live high priority request preempts queued low prewarm', (
    tester,
  ) async {
    final started = <String>[];
    final completers = <String, Completer<ui.Image>>{};
    final manager = ImageMemoryManager.forTesting(
      maxConcurrentDecodes: 1,
      loader: (path, size) {
        final key = '$path@$size';
        started.add(key);
        return (completers[key] = Completer<ui.Image>()).future;
      },
    );
    final proxy = manager.requireProxy();
    final token = Object();

    // Fill the single decode slot.
    unawaited(
      manager.loadImage(
        ImageKey('slot.jpg', 120),
        proxy,
        priority: ImageDecodePriority.normal,
      ),
    );
    // Queue a low-priority prewarm while slot is occupied.
    manager.schedulePrewarm(
      [(path: 'pre.jpg', size: 120)],
      token: token,
      maxPerFrame: 1,
      maxActiveForPrewarm: 2,
    );
    await tester.pump();
    await tester.idle();

    // Enqueue a high-priority live decode; it must preempt queued prewarm.
    final liveFuture = manager.loadImage(
      ImageKey('urgent.jpg', 120),
      proxy,
      priority: ImageDecodePriority.high,
    );

    completers['slot.jpg@120']!.complete(await _makeTestImage(8, 8));
    await tester.pump();
    await tester.idle();

    expect(started, ['slot.jpg@120', 'urgent.jpg@120']);

    completers['urgent.jpg@120']!.complete(await _makeTestImage(8, 8));
    await liveFuture;
    await tester.pump();
    await tester.idle();

    expect(started, ['slot.jpg@120', 'urgent.jpg@120', 'pre.jpg@120']);

    completers['pre.jpg@120']!.complete(await _makeTestImage(8, 8));
    proxy.dispose();
    await tester.pump();
  });

  testWidgets('shares in-flight future, keeps refCount 0, and allows LRU eviction', (
    tester,
  ) async {
    var loadCalls = 0;
    final completers = <String, Completer<ui.Image>>{};
    final manager = ImageMemoryManager.forTesting(
      maxCacheEntries: 1,
      maxConcurrentDecodes: 4,
      loader: (path, size) {
        loadCalls++;
        final key = '$path@$size';
        return (completers[key] = Completer<ui.Image>()).future;
      },
    );
    final token = Object();
    final proxy = manager.requireProxy();

    manager.schedulePrewarm(
      [(path: 'shared.jpg', size: 80), (path: 'evict.jpg', size: 80)],
      token: token,
      maxPerFrame: 1,
      maxActiveForPrewarm: 2,
    );

    await tester.pump();
    await tester.idle();
    expect(loadCalls, 1);

    // Live request joins the exact same in-flight future.
    final liveFuture = manager.loadImage(
      ImageKey('shared.jpg', 80),
      proxy,
      priority: ImageDecodePriority.high,
    );
    expect(loadCalls, 1);

    final sharedImage = await _makeTestImage(8, 8);
    completers['shared.jpg@80']!.complete(sharedImage);
    expect(identical(await liveFuture, sharedImage), isTrue);

    // Release proxy so shared.jpg@80 has refCount == 0 and becomes evictable.
    manager.releaseImage(ImageKey('shared.jpg', 80), proxy);

    // Second prewarm finishes and evicts the refCount == 0 entry under limit 1.
    await tester.pump();
    await tester.idle();
    completers['evict.jpg@80']!.complete(await _makeTestImage(8, 8));
    await tester.pump();
    await tester.idle();

    expect(manager.cachedCount, 1);
    expect(manager.getCachedImage(ImageKey('shared.jpg', 80), proxy), isNull);
    expect(
      manager.getCachedImage(ImageKey('evict.jpg', 80), proxy),
      isNotNull,
    );

    proxy.dispose();
  });

  testWidgets('cancelPrewarm stops remaining queued items cleanly', (
    tester,
  ) async {
    final started = <String>[];
    final completers = <String, Completer<ui.Image>>{};
    final manager = ImageMemoryManager.forTesting(
      maxConcurrentDecodes: 4,
      loader: (path, size) {
        final key = '$path@$size';
        started.add(key);
        return (completers[key] = Completer<ui.Image>()).future;
      },
    );
    final token = Object();

    manager.schedulePrewarm(
      [
        (path: '1.jpg', size: 120),
        (path: '2.jpg', size: 120),
        (path: '3.jpg', size: 120),
      ],
      token: token,
      maxPerFrame: 1,
      maxActiveForPrewarm: 2,
    );

    await tester.pump();
    await tester.idle();
    expect(started, ['1.jpg@120']);
    expect(manager.pendingPrewarmCount, 2);

    manager.cancelPrewarm(token);
    expect(manager.pendingPrewarmCount, 0);

    completers['1.jpg@120']!.complete(await _makeTestImage(8, 8));
    await tester.pump();
    await tester.idle();
    await tester.pump();
    await tester.idle();

    expect(started, ['1.jpg@120']);
  });

  testWidgets(
    'schedules zero idle callbacks while activeDecodes >= maxActiveForPrewarm',
    (tester) async {
      final started = <String>[];
      final completers = <String, Completer<ui.Image>>{};
      final manager = ImageMemoryManager.forTesting(
        maxConcurrentDecodes: 4,
        loader: (path, size) {
          final key = '$path@$size';
          started.add(key);
          return (completers[key] = Completer<ui.Image>()).future;
        },
      );
      final liveProxy = manager.requireProxy();
      final tokenA = Object();
      final tokenB = Object();

      // Occupy 2 slots so activeDecodes == maxActiveForPrewarm (2).
      unawaited(
        manager.loadImage(
          ImageKey('live1.jpg', 120),
          liveProxy,
          priority: ImageDecodePriority.high,
        ),
      );
      unawaited(
        manager.loadImage(
          ImageKey('live2.jpg', 120),
          liveProxy,
          priority: ImageDecodePriority.high,
        ),
      );
      expect(manager.activeDecodeCount, 2);

      // Schedule multiple prewarm batches while slots are saturated.
      manager.schedulePrewarm(
        [(path: 'p1.jpg', size: 120), (path: 'p2.jpg', size: 120)],
        token: tokenA,
        maxPerFrame: 2,
        maxActiveForPrewarm: 2,
      );
      manager.schedulePrewarm(
        [(path: 'p3.jpg', size: 120)],
        token: tokenB,
        maxPerFrame: 2,
        maxActiveForPrewarm: 2,
      );

      // Must NOT schedule any post-frame or Priority.idle callback while busy.
      expect(manager.isPrewarmScheduled, isFalse);
      expect(manager.prewarmIdleScheduleCount, 0);
      expect(manager.pendingPrewarmCount, 3);

      // Even after multiple frames and idle ticks, zero idle callbacks fire.
      for (var i = 0; i < 5; i++) {
        await tester.pump();
        await tester.idle();
      }
      expect(manager.isPrewarmScheduled, isFalse);
      expect(manager.prewarmIdleScheduleCount, 0);
      expect(started, ['live1.jpg@120', 'live2.jpg@120']);

      // Completing one live decode frees a slot and schedules exactly ONE
      // idle slice for both pending batches.
      completers['live1.jpg@120']!.complete(await _makeTestImage(8, 8));
      await tester.pump();
      await tester.pump();
      await tester.idle();

      expect(manager.prewarmIdleScheduleCount, 1);
      expect(started, ['live1.jpg@120', 'live2.jpg@120', 'p1.jpg@120']);
      expect(manager.activeDecodeCount, 2);

      // Prewarm filled the slot back to maxActiveForPrewarm (2), so NO extra
      // follow-up idle callback may be scheduled while still busy.
      expect(manager.isPrewarmScheduled, isFalse);
      for (var i = 0; i < 5; i++) {
        await tester.pump();
        await tester.idle();
      }
      expect(manager.prewarmIdleScheduleCount, 1);
      expect(manager.pendingPrewarmCount, 2);

      // Complete remaining decodes and clean up.
      manager.cancelPrewarm(tokenA);
      manager.cancelPrewarm(tokenB);
      for (final entry in completers.entries) {
        if (!entry.value.isCompleted) {
          entry.value.complete(await _makeTestImage(8, 8));
        }
      }
      liveProxy.dispose();
      await tester.pump();
    },
  );

  test('prewarm size helper matches FastFlipCoverGrid FlipTile formula', () {
    expect(FastFlipCoverGrid.gridCountForPathCount(1), 1);
    expect(FastFlipCoverGrid.gridCountForPathCount(3), 1);
    expect(FastFlipCoverGrid.gridCountForPathCount(4), 2);
    expect(FastFlipCoverGrid.gridCountForPathCount(8), 2);
    expect(FastFlipCoverGrid.gridCountForPathCount(9), 3);

    expect(
      FastFlipCoverGrid.targetPixelSize(
        size: FlipTile.coverSize,
        gridCount: 1,
        devicePixelRatio: 1.0,
      ),
      120,
    );
    expect(
      FastFlipCoverGrid.targetPixelSize(
        size: FlipTile.coverSize,
        gridCount: 2,
        devicePixelRatio: 1.5,
      ),
      120,
    );
    expect(
      FastFlipCoverGrid.targetPixelSize(
        size: FlipTile.coverSize,
        gridCount: 3,
        devicePixelRatio: 2.0,
      ),
      80,
    );
    expect(
      filterDuplicateCoverPaths(['a', 'a', '', ' ', '', ' ', '', ' ', 'b']),
      ['a', '', ' ', '', ' ', '', 'b'],
    );
  });
}
