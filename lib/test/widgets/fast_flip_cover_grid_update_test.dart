import 'dart:async';
import 'dart:ui' as ui;

import 'package:clock/clock.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../widgets/tile/fast_flip_cover_grid.dart';
import '../../widgets/tile/utils/flip_grid_painter.dart';
import '../../widgets/tile/utils/image_memory_manager.dart';
import '../../widgets/tile/utils/image_proxy.dart';

class _ImageProxy extends ImageProxy {
  _ImageProxy() : super(manager: ImageMemoryManager());
  final requests = <String, Completer<ui.Image>>{};
  @override
  ui.Image? getCachedImage(String path, int size) => null;
  @override
  Future<ui.Image> requestImage(String path, int size) =>
      (requests[path] = Completer<ui.Image>()).future;
  @override
  void dispose() {}
}

class _ServingProxy extends ImageProxy {
  _ServingProxy(this.images) : super(manager: ImageMemoryManager());
  final Map<String, ui.Image> images;
  @override
  ui.Image? getCachedImage(String path, int size) => null;
  @override
  Future<ui.Image> requestImage(String path, int size) =>
      Future.value(images[path]);
  @override
  void dispose() {}
}

Future<ui.Image> _image() async {
  final recorder = ui.PictureRecorder();
  final canvas = Canvas(recorder);
  canvas.drawRect(const Rect.fromLTWH(0, 0, 2, 2), Paint()..color = Colors.red);
  return recorder.endRecording().toImage(2, 2);
}

void main() {
  group('the cover a cell turns to', () {
    test('is none while every cover is shown', () {
      const covers = ['a', 'b', 'c', 'd'];
      for (final r in [0.0, 0.3, 0.99]) {
        expect(freeCover(covers, covers.toSet(), r), isNull);
      }
    });

    test('is never one that is shown or about to be', () {
      const covers = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'];
      const inUse = {'a', 'c', 'e', 'g', 'h'};
      final picked = {
        for (var i = 0; i < 100; i += 1) freeCover(covers, inUse, i / 100),
      };
      expect(picked, {'b', 'd', 'f'});
    });
  });

  testWidgets(
    'a card that a reload gives another collection shows its covers',
    (tester) async {
      final proxy = _ImageProxy();
      // The card a list kept on screen while it reloads passes new paths to.
      Widget grid(List<String> paths) => FluentApp(
        home: Center(
          child: SizedBox(
            width: 100,
            height: 100,
            child: FastFlipCoverGrid(
              paths: paths,
              size: 100,
              name: 'card',
              colors: [Colors.red],
              imageProxy: proxy,
            ),
          ),
        ),
      );
      FlipGridPainter painter() =>
          tester
                  .widget<CustomPaint>(
                    find.descendant(
                      of: find.byType(FastFlipCoverGrid),
                      matching: find.byType(CustomPaint),
                    ),
                  )
                  .painter!
              as FlipGridPainter;

      await tester.pumpWidget(grid(const ['a']));
      final a = await _image();
      proxy.requests['a']!.complete(a);
      await tester.pump();
      expect(painter().images.single, same(a));

      await tester.pumpWidget(grid(const ['b']));
      expect(proxy.requests.keys, contains('b'));
      expect(painter().images.single, isNull);
      final b = await _image();
      proxy.requests['b']!.complete(b);
      await tester.pump();
      expect(painter().images.single, same(b));

      // Covers enough to flip start the flip timer, and one cover stops it.
      await tester.pumpWidget(grid(const ['c', 'd', 'e', 'f']));
      expect(painter().gridCount, 2);
      await tester.pump(const Duration(seconds: 10));
      await tester.pumpWidget(grid(const ['g']));
      expect(painter().gridCount, 1);
      await tester.pumpWidget(const SizedBox());
      a.dispose();
      b.dispose();
    },
  );

  test('a grid painted with another cell count repaints', () {
    FlipGridPainter painter(int gridCount) => FlipGridPainter(
      const [],
      rotates: const [0],
      fallbackColors: const [Color(0xFFFF0000)],
      gridCount: gridCount,
    );
    expect(painter(3).shouldRepaint(painter(2)), isTrue);
  });

  testWidgets(
    'no two cells show the same cover over several rounds of flipping',
    (tester) async {
      // Four cells and six covers, so two covers are free to turn to.
      final paths = ['a', 'b', 'c', 'd', 'e', 'f'];
      final images = (await tester.runAsync(
        () async => {for (final path in paths) path: await _image()},
      ))!;
      final pathOf = {
        for (final entry in images.entries) entry.value: entry.key,
      };
      // The grid seeds its picks with the time, and the test clock starts at the
      // wall clock, so the test starts its own clock at a fixed time.
      final testClock = clock;
      final origin = testClock.now();
      final fixed = Clock(
        () =>
            DateTime.utc(2026, 11, 24).add(testClock.now().difference(origin)),
      );
      await withClock(fixed, () async {
        await tester.pumpWidget(
          FluentApp(
            home: Center(
              child: SizedBox(
                width: 100,
                height: 100,
                child: FastFlipCoverGrid(
                  paths: paths,
                  size: 100,
                  name: 'card',
                  colors: [Colors.red],
                  speed: 50,
                  imageProxy: _ServingProxy(images),
                ),
              ),
            ),
          ),
        );
        final painter =
            tester
                    .widget<CustomPaint>(
                      find.descendant(
                        of: find.byType(FastFlipCoverGrid),
                        matching: find.byType(CustomPaint),
                      ),
                    )
                    .painter!
                as FlipGridPainter;
        expect(painter.gridCount, 2);

        // The timer and the flip run on the test clock, so a round is a pump.
        void check(String when) {
          final shown = [for (final image in painter.images) pathOf[image]];
          expect(shown, everyElement(isNotNull));
          expect(
            shown.toSet().length,
            shown.length,
            reason: '$when the cells show $shown',
          );
        }

        for (var round = 0; round < 20; round += 1) {
          await tester.pump(const Duration(seconds: flipInterval + 1));
          check('after the timer of round $round');
          for (var frame = 0; frame < 10; frame += 1) {
            await tester.pump(const Duration(milliseconds: 20));
            check('in frame $frame of round $round');
          }
        }
        await tester.pumpWidget(const SizedBox());
      });
      for (final image in images.values) {
        image.dispose();
      }
    },
  );

  testWidgets('reordering the same covers does not reset or blank the grid', (
    tester,
  ) async {
    final paths = ['a', 'b', 'c', 'd'];
    final images = (await tester.runAsync(
      () async => {for (final path in paths) path: await _image()},
    ))!;
    var requestCount = 0;
    final proxy = _CountingProxy(images, () => requestCount++);

    Widget grid(List<String> p) => FluentApp(
      home: Center(
        child: SizedBox(
          width: 100,
          height: 100,
          child: FastFlipCoverGrid(
            paths: p,
            size: 100,
            name: 'card',
            colors: [Colors.red],
            imageProxy: proxy,
          ),
        ),
      ),
    );

    FlipGridPainter painter() =>
        tester
                .widget<CustomPaint>(
                  find.descendant(
                    of: find.byType(FastFlipCoverGrid),
                    matching: find.byType(CustomPaint),
                  ),
                )
                .painter!
            as FlipGridPainter;

    await tester.pumpWidget(grid(const ['a', 'b', 'c', 'd']));
    await tester.pump();
    final beforeImages = List<ui.Image?>.from(painter().images);
    expect(beforeImages, everyElement(isNotNull));
    final beforeRequests = requestCount;

    // Same covers in a different order (e.g. HashMap reload): must not jump or blank.
    await tester.pumpWidget(grid(const ['c', 'a', 'd', 'b']));
    await tester.pump();
    expect(painter().images, orderedEquals(beforeImages));
    expect(requestCount, beforeRequests);

    await tester.pumpWidget(const SizedBox());
    for (final image in images.values) {
      image.dispose();
    }
  });

  testWidgets('changing duplicate cover counts rebuilds the grid size', (
    tester,
  ) async {
    final proxy = _ImageProxy();
    Widget grid(List<String> p) => FluentApp(
      home: Center(
        child: SizedBox(
          width: 100,
          height: 100,
          child: FastFlipCoverGrid(
            paths: p,
            size: 100,
            name: 'card',
            colors: [Colors.red],
            imageProxy: proxy,
          ),
        ),
      ),
    );
    FlipGridPainter painter() =>
        tester
                .widget<CustomPaint>(
                  find.descendant(
                    of: find.byType(FastFlipCoverGrid),
                    matching: find.byType(CustomPaint),
                  ),
                )
                .painter!
            as FlipGridPainter;

    await tester.pumpWidget(grid(const ['', 'a', 'b']));
    expect(painter().gridCount, 1);

    await tester.pumpWidget(grid(const ['', '', 'a', 'b']));
    expect(painter().gridCount, 2);

    await tester.pumpWidget(const SizedBox());
  });

  testWidgets(
    'a failing cover load releases its key, keeps remaining covers, and does not stall future flips',
    (tester) async {
      final paths = ['bad', 'g1', 'g2', 'g3', 'g4'];
      final images = (await tester.runAsync(
        () async => {
          for (final path in paths.where((p) => p != 'bad'))
            path: await _image(),
        },
      ))!;
      final proxy = _FailingOneProxy('bad', images);
      final testClock = clock;
      final origin = testClock.now();
      final fixed = Clock(
        () =>
            DateTime.utc(2026, 11, 24).add(testClock.now().difference(origin)),
      );

      await withClock(fixed, () async {
        await tester.pumpWidget(
          FluentApp(
            home: Center(
              child: SizedBox(
                width: 100,
                height: 100,
                child: FastFlipCoverGrid(
                  paths: paths,
                  size: 100,
                  name: 'card',
                  colors: [Colors.red],
                  speed: 50,
                  imageProxy: proxy,
                ),
              ),
            ),
          ),
        );
        await tester.pump();
        expect(tester.takeException(), isNull);
        expect(proxy.requested, contains('bad'));
        expect(proxy.released, contains('bad'));
        expect(proxy.requested, containsAll(['g1', 'g2', 'g3']));

        FlipGridPainter painter() =>
            tester
                    .widget<CustomPaint>(
                      find.descendant(
                        of: find.byType(FastFlipCoverGrid),
                        matching: find.byType(CustomPaint),
                      ),
                    )
                    .painter!
                as FlipGridPainter;

        // Remaining covers still render even though one load failed.
        expect(painter().images.whereType<ui.Image>().length, greaterThan(0));

        // Advance past flipInterval; if _isExecuting stayed stuck after the
        // failed Future.wait, no further flips or cover requests would occur.
        final requestsBeforeFlip = proxy.requested.length;
        for (var round = 0; round < 3; round += 1) {
          await tester.pump(const Duration(seconds: flipInterval + 1));
          await tester.pump(const Duration(milliseconds: 100));
        }
        expect(tester.takeException(), isNull);
        expect(proxy.requested.length, greaterThan(requestsBeforeFlip));

        await tester.pumpWidget(const SizedBox());
      });
      for (final image in images.values) {
        image.dispose();
      }
    },
  );
}

class _CountingProxy extends ImageProxy {
  _CountingProxy(this.images, this.onRequest)
    : super(manager: ImageMemoryManager());
  final Map<String, ui.Image> images;
  final VoidCallback onRequest;
  @override
  ui.Image? getCachedImage(String path, int size) => images[path];
  @override
  Future<ui.Image> requestImage(String path, int size) {
    onRequest();
    return Future.value(images[path]);
  }

  @override
  void dispose() {}
}

class _FailingOneProxy extends ImageProxy {
  _FailingOneProxy(this.failingPath, this.images)
    : super(manager: ImageMemoryManager());
  final String failingPath;
  final Map<String, ui.Image> images;
  final requested = <String>[];
  final released = <String>[];
  @override
  ui.Image? getCachedImage(String path, int size) => null;
  @override
  Future<ui.Image> requestImage(String path, int size) {
    requested.add(path);
    if (path == failingPath) {
      return Future.error(Exception('evicted'));
    }
    return Future.value(images[path]);
  }

  @override
  void release(String path, int size) {
    released.add(path);
  }

  @override
  void dispose() {}
}
