import 'dart:async';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import 'package:rune/widgets/ax_reveal/ax_reveal.dart';
import 'package:rune/widgets/ax_reveal/utils/reveal_effect_painter.dart';
import 'package:rune/widgets/ax_reveal/widgets/reveal_effect_context.dart';
import 'package:rune/widgets/start_screen/managed_start_screen_item.dart';
import 'package:rune/widgets/start_screen/providers/start_screen_layout_manager.dart';
import 'package:rune/widgets/tile/cover_art.dart';
import 'package:rune/widgets/tile/fast_flip_cover_grid.dart';
import 'package:rune/widgets/tile/utils/image_memory_manager.dart';
import 'package:rune/widgets/tile/utils/image_proxy.dart';
import 'package:rune/widgets/turntile/managed_turntile_screen_item.dart';

Future<ui.Image> _solidImage([Color color = const Color(0xFFFF0000)]) async {
  final recorder = ui.PictureRecorder();
  Canvas(
    recorder,
  ).drawRect(const Rect.fromLTWH(0, 0, 2, 2), Paint()..color = color);
  return recorder.endRecording().toImage(2, 2);
}

class _ControlledProxy extends ImageProxy {
  _ControlledProxy({Map<String, ui.Image>? warm})
    : warmCache = warm ?? {},
      super(manager: ImageMemoryManager());

  final Map<String, ui.Image> warmCache;
  final Map<String, Completer<ui.Image>> requests = {};
  final List<(String, ImageDecodePriority)> priorityLog = [];

  @override
  ui.Image? getCachedImage(String path, int size) => warmCache[path];

  @override
  Future<ui.Image> requestImageWithPriority(
    String path,
    int size,
    ImageDecodePriority priority,
  ) {
    priorityLog.add((path, priority));
    return (requests[path] = Completer<ui.Image>()).future;
  }

  @override
  Future<ui.Image> requestImage(String path, int size) {
    return (requests[path] = Completer<ui.Image>()).future;
  }

  @override
  void dispose() {}
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('ImageMemoryManager LRU cache and prioritized bounded queue', () {
    test(
      'retains unreferenced images in LRU cache and evicts oldest past capacity',
      () async {
        final created = <String, ui.Image>{};
        final manager = ImageMemoryManager.forTesting(
          maxCacheEntries: 2,
          maxConcurrentDecodes: 4,
          loader: (path, size) async {
            final img = await _solidImage();
            created[path] = img;
            return img;
          },
        );

        final p1 = manager.requireProxy();
        final imgA = await p1.requestImage('a', 64);
        await p1.requestImage('b', 64);
        p1.dispose();

        // Wait longer than the legacy 200ms cleanup timer; both entries must stay warm.
        await Future<void>.delayed(const Duration(milliseconds: 250));
        expect(manager.cachedCount, 2);

        // Touch 'a' so 'b' becomes least-recently-used.
        final p2 = manager.requireProxy();
        expect(p2.getCachedImage('a', 64), same(imgA));
        p2.dispose();

        // Loading 'c' exceeds maxCacheEntries (2) and evicts 'b', keeping 'a' and 'c'.
        final p3 = manager.requireProxy();
        final imgC = await p3.requestImage('c', 64);
        expect(manager.cachedCount, 2);
        expect(p3.getCachedImage('a', 64), same(imgA));
        expect(p3.getCachedImage('b', 64), isNull);
        expect(p3.getCachedImage('c', 64), same(imgC));
        p3.dispose();

        imgA.dispose();
        imgC.dispose();
      },
    );

    test(
      'enforces maxConcurrentDecodes, runs high priority before low, and skips cancelled queued tasks',
      () async {
        final started = <String>[];
        final pending = <String, Completer<ui.Image>>{};
        var maxObservedActive = 0;
        var currentActive = 0;

        final manager = ImageMemoryManager.forTesting(
          maxCacheEntries: 16,
          maxConcurrentDecodes: 2,
          loader: (path, size) {
            started.add(path);
            currentActive++;
            if (currentActive > maxObservedActive) {
              maxObservedActive = currentActive;
            }
            final completer = Completer<ui.Image>();
            pending[path] = completer;
            return completer.future.whenComplete(() {
              currentActive--;
            });
          },
        );

        final activeProxy = manager.requireProxy();
        final cancelledProxy = manager.requireProxy();

        // Fill the 2 active decode slots.
        final f1 = activeProxy.requestImageWithPriority(
          'slot1',
          64,
          ImageDecodePriority.high,
        );
        final f2 = activeProxy.requestImageWithPriority(
          'slot2',
          64,
          ImageDecodePriority.high,
        );

        // Queue low, cancelled, and high priority tasks behind the 2 active slots.
        final fLow = activeProxy.requestImageWithPriority(
          'low_back',
          64,
          ImageDecodePriority.low,
        );
        final fCancelled = cancelledProxy.requestImageWithPriority(
          'cancelled_tile',
          64,
          ImageDecodePriority.high,
        );
        final fHigh = activeProxy.requestImageWithPriority(
          'high_front',
          64,
          ImageDecodePriority.high,
        );
        final fPromoted = activeProxy.requestImageWithPriority(
          'promoted',
          64,
          ImageDecodePriority.low,
        );
        // Re-requesting the queued low-priority key at high priority promotes it.
        activeProxy.requestImageWithPriority(
          'promoted',
          64,
          ImageDecodePriority.high,
        );

        expect(manager.activeDecodeCount, 2);
        expect(manager.queuedCount, 4);
        expect(started, ['slot1', 'slot2']);

        // Dispose cancelledProxy before its queued task starts.
        final cancelExpectation = expectLater(
          fCancelled,
          throwsA(isA<ImageDecodeCancelledException>()),
        );
        cancelledProxy.dispose();
        await cancelExpectation;
        expect(manager.queuedCount, 3);

        // Finish active slots and verify high/promoted tasks run before low_back.
        final images = <ui.Image>[];
        Future<void> finish(String key) async {
          final img = await _solidImage();
          images.add(img);
          pending[key]!.complete(img);
          await Future<void>.delayed(Duration.zero);
        }

        await finish('slot1');
        await finish('slot2');
        expect(started, ['slot1', 'slot2', 'high_front', 'promoted']);

        await finish('high_front');
        await finish('promoted');
        expect(started, [
          'slot1',
          'slot2',
          'high_front',
          'promoted',
          'low_back',
        ]);
        expect(started, isNot(contains('cancelled_tile')));

        await finish('low_back');
        await Future.wait([f1, f2, fHigh, fPromoted, fLow]);
        expect(maxObservedActive, 2);

        activeProxy.dispose();
        for (final img in images) {
          img.dispose();
        }
      },
    );
  });

  group('FastFlipCoverGrid transparent-until-decoded and reveal coordination', () {
    testWidgets(
      'standalone grid stays transparent until front-face decode finishes, then fades in and settles',
      (tester) async {
        final proxy = _ControlledProxy();
        await tester.pumpWidget(
          FluentApp(
            home: Center(
              child: SizedBox(
                width: 100,
                height: 100,
                child: FastFlipCoverGrid(
                  paths: const ['a', 'b', 'c', 'd', 'e'],
                  size: 100,
                  name: 'tile',
                  colors: [Colors.red],
                  imageProxy: proxy,
                ),
              ),
            ),
          ),
        );

        // Before front-face decode completes, grid is transparent (opacity 0.0).
        final opacityFinder = find.descendant(
          of: find.byType(FastFlipCoverGrid),
          matching: find.byType(AnimatedOpacity),
        );
        expect(opacityFinder, findsOneWidget);
        expect(tester.widget<AnimatedOpacity>(opacityFinder).opacity, 0.0);

        // Visible front-face requests are queued at high priority before hidden back faces.
        expect(proxy.priorityLog, isNotEmpty);
        expect(
          proxy.priorityLog.every((e) => e.$2 == ImageDecodePriority.high),
          isTrue,
        );

        // Complete all currently requested visible front-face images.
        final decoded = <ui.Image>[];
        for (final completer in proxy.requests.values.toList()) {
          final img = await tester.runAsync(_solidImage);
          decoded.add(img!);
          completer.complete(img);
        }
        await tester.pump();

        // Opacity target flips to 1.0 in a single transition.
        expect(tester.widget<AnimatedOpacity>(opacityFinder).opacity, 1.0);

        // After the fade settles, AnimatedOpacity is unwrapped.
        await tester.pumpAndSettle();
        expect(opacityFinder, findsNothing);

        await tester.pumpWidget(const SizedBox());
        for (final img in decoded) {
          img.dispose();
        }
      },
    );

    testWidgets(
      'standalone grid displays immediately without AnimatedOpacity on warm cache hit',
      (tester) async {
        final imgA = (await tester.runAsync(_solidImage))!;
        final proxy = _ControlledProxy(warm: {'a': imgA});

        await tester.pumpWidget(
          FluentApp(
            home: Center(
              child: SizedBox(
                width: 100,
                height: 100,
                child: FastFlipCoverGrid(
                  paths: const ['a'],
                  size: 100,
                  name: 'warm',
                  colors: [Colors.red],
                  imageProxy: proxy,
                ),
              ),
            ),
          ),
        );

        expect(
          find.descendant(
            of: find.byType(FastFlipCoverGrid),
            matching: find.byType(AnimatedOpacity),
          ),
          findsNothing,
        );
        expect(proxy.requests, isEmpty);

        await tester.pumpWidget(const SizedBox());
        imgA.dispose();
      },
    );

    testWidgets(
      'ManagedTurntileScreenItem holds 3D flip-in until cover decodes, reveals once, and unwraps Transform when settled',
      (tester) async {
        final layout = StartScreenLayoutManager();
        addTearDown(layout.dispose);
        final proxy = _ControlledProxy();

        await tester.pumpWidget(
          FluentApp(
            home: ChangeNotifierProvider<StartScreenLayoutManager>.value(
              value: layout,
              child: Center(
                child: SizedBox(
                  width: 100,
                  height: 100,
                  child: ManagedTurntileScreenItem(
                    groupId: 0,
                    row: 0,
                    column: 0,
                    child: FastFlipCoverGrid(
                      paths: const ['cover_a'],
                      size: 100,
                      name: 'turntile',
                      colors: [Colors.red],
                      imageProxy: proxy,
                    ),
                  ),
                ),
              ),
            ),
          ),
        );

        // No competing AnimatedOpacity inside FastFlipCoverGrid when scoped.
        expect(
          find.descendant(
            of: find.byType(FastFlipCoverGrid),
            matching: find.byType(AnimatedOpacity),
          ),
          findsNothing,
        );

        // Trigger entrance animation while image is still decoding.
        layout.playAnimations();
        await tester.pump(const Duration(milliseconds: 200));

        // Tile stays at opacity 0.0 and does not start the 3D flip-in prematurely.
        final fadeFinder = find.descendant(
          of: find.byType(ManagedTurntileScreenItem),
          matching: find.byType(FadeTransition),
        );
        expect(fadeFinder, findsOneWidget);
        expect(tester.widget<FadeTransition>(fadeFinder).opacity.value, 0.0);

        // Complete decode -> single entrance animation runs and then unwraps.
        final img = (await tester.runAsync(_solidImage))!;
        proxy.requests['cover_a']!.complete(img);
        await tester.pump();
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 200));
        expect(
          tester.widget<FadeTransition>(fadeFinder).opacity.value,
          greaterThan(0.0),
        );

        await tester.pumpAndSettle();
        expect(fadeFinder, findsNothing);
        expect(
          find.descendant(
            of: find.byType(ManagedTurntileScreenItem),
            matching: find.byType(Transform),
          ),
          findsNothing,
        );

        await tester.pumpWidget(const SizedBox());
        img.dispose();
      },
    );

    testWidgets(
      'ManagedStartScreenItem unwraps FadeTransition after warm-cache scroll-in',
      (tester) async {
        final layout = StartScreenLayoutManager();
        addTearDown(layout.dispose);
        // Mark initial entrance finished so new tiles mount with skipAnimation == true.
        layout.registerItem(99, 0, 0, () {});
        layout.playAnimations();
        await tester.pump(const Duration(milliseconds: 100));

        final img = (await tester.runAsync(_solidImage))!;
        final proxy = _ControlledProxy(warm: {'warm_a': img});

        await tester.pumpWidget(
          FluentApp(
            home: ChangeNotifierProvider<StartScreenLayoutManager>.value(
              value: layout,
              child: Center(
                child: ManagedStartScreenItem(
                  groupId: 0,
                  row: 0,
                  column: 0,
                  width: 100,
                  height: 100,
                  child: FastFlipCoverGrid(
                    paths: const ['warm_a'],
                    size: 100,
                    name: 'warm_start',
                    colors: [Colors.red],
                    imageProxy: proxy,
                  ),
                ),
              ),
            ),
          ),
        );

        // Post-frame settled unwrap removes FadeTransition on warm cache hit.
        await tester.pump();
        expect(
          find.descendant(
            of: find.byType(ManagedStartScreenItem),
            matching: find.byType(FadeTransition),
          ),
          findsNothing,
        );

        await tester.pumpWidget(const SizedBox());
        img.dispose();
      },
    );

    testWidgets(
      'ManagedStartScreenItem reveals to opacity 1.0 when cold-cache FastFlipCoverGrid is replaced mid-decode',
      (tester) async {
        final layout = StartScreenLayoutManager();
        addTearDown(layout.dispose);
        final proxy = _ControlledProxy();

        Widget buildTree(Widget child) {
          return FluentApp(
            home: ChangeNotifierProvider<StartScreenLayoutManager>.value(
              value: layout,
              child: Center(
                child: ManagedStartScreenItem(
                  groupId: 0,
                  row: 0,
                  column: 0,
                  width: 100,
                  height: 100,
                  child: child,
                ),
              ),
            ),
          );
        }

        await tester.pumpWidget(
          buildTree(
            FastFlipCoverGrid(
              paths: const ['cold_mid_decode'],
              size: 100,
              name: 'cold_start',
              colors: [Colors.red],
              imageProxy: proxy,
            ),
          ),
        );

        // Trigger entrance animation while decode is still in flight.
        layout.playAnimations();
        await tester.pump(const Duration(milliseconds: 200));

        final fadeFinder = find.descendant(
          of: find.byType(ManagedStartScreenItem),
          matching: find.byType(FadeTransition),
        );
        expect(fadeFinder, findsOneWidget);
        expect(tester.widget<FadeTransition>(fadeFinder).opacity.value, 0.0);

        // Swap out the cold-cache grid for a fallback widget before decode finishes.
        const fallbackKey = ValueKey('empty_fallback');
        await tester.pumpWidget(buildTree(const SizedBox(key: fallbackKey)));

        // Deferred clearContentGate notification starts the reveal animation.
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 150));
        expect(
          tester.widget<FadeTransition>(fadeFinder).opacity.value,
          greaterThan(0.0),
        );

        // Reveal finishes to opacity 1.0 and unwraps FadeTransition.
        await tester.pumpAndSettle();
        expect(fadeFinder, findsNothing);
        expect(find.byKey(fallbackKey), findsOneWidget);

        await tester.pumpWidget(const SizedBox());
      },
    );
  });

  group('CoverArt synchronous local-path rendering', () {
    testWidgets(
      'renders Image.file synchronously on frame 1 with no EmptyCoverArt flash',
      (tester) async {
        final dir = await tester.runAsync(
          () => Directory.systemTemp.createTemp('rune-cover-art-test-'),
        );
        addTearDown(() async {
          await tester.runAsync(() => dir!.delete(recursive: true));
        });

        final file = File('${dir!.path}/cover.png');
        await tester.runAsync(() async {
          final img = await _solidImage(Colors.blue);
          final data = await img.toByteData(format: ui.ImageByteFormat.png);
          img.dispose();
          await file.writeAsBytes(data!.buffer.asUint8List());
        });

        await tester.pumpWidget(
          FluentApp(
            home: Center(child: CoverArt(path: file.path, size: 64)),
          ),
        );

        // First frame immediately mounts Image without FutureBuilder or EmptyCoverArt.
        expect(find.byType(Image), findsOneWidget);
        expect(find.byType(EmptyCoverArt), findsNothing);
        expect(find.byType(FutureBuilder<String>), findsNothing);
      },
    );
  });

  group('RevealEffectContext idle short-circuit and viewport pruning', () {
    testWidgets(
      'forceRefresh does not schedule a frame when pointer is null and no light is active',
      (tester) async {
        await tester.pumpWidget(
          const FluentApp(
            home: RevealEffectContext(
              child: SizedBox(
                width: 60,
                height: 60,
                child: AxReveal(child: SizedBox.expand()),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        final state = tester.state<RevealEffectContextState>(
          find.byType(RevealEffectContext),
        );
        expect(tester.binding.hasScheduledFrame, isFalse);
        state.forceRefresh();
        expect(tester.binding.hasScheduledFrame, isFalse);
      },
    );

    testWidgets(
      'prunes units outside scrollable viewport band while preserving hover inside viewport',
      (tester) async {
        await tester.pumpWidget(
          FluentApp(
            home: RevealEffectContext(
              child: Align(
                alignment: Alignment.topLeft,
                child: SizedBox(
                  width: 120,
                  height: 120,
                  child: ListView(
                    children: const [
                      SizedBox(
                        width: 120,
                        height: 60,
                        child: AxReveal(child: SizedBox.expand()),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        final state = tester.state<RevealEffectContextState>(
          find.byType(RevealEffectContext),
        );

        RevealEffectPainter? currentPainter() {
          final painters = tester
              .widgetList<CustomPaint>(
                find.descendant(
                  of: find.byType(AxReveal),
                  matching: find.byType(CustomPaint),
                ),
              )
              .map((p) => p.foregroundPainter)
              .whereType<RevealEffectPainter>()
              .toList();
          if (painters.isEmpty) return null;
          return painters.single;
        }

        // Pointer inside viewport lights up the reveal surface.
        state.updateMousePosition(const Offset(40, 30));
        await tester.pumpAndSettle();
        expect(currentPainter()?.mousePosition, const Offset(40, 30));

        // Pointer far outside scrollable viewport band clears the light.
        state.updateMousePosition(const Offset(750, 550));
        await tester.pumpAndSettle();
        expect(currentPainter(), isNull);
      },
    );
  });
}
