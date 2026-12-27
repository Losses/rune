import 'dart:async';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../widgets/start_screen/managed_start_screen_item.dart';
import '../../widgets/start_screen/providers/start_screen_layout_manager.dart';
import '../../widgets/tile/fast_flip_cover_grid.dart';
import '../../widgets/tile/utils/image_memory_manager.dart';
import '../../widgets/tile/utils/image_proxy.dart';
import '../../widgets/tile/utils/tile_reveal_scope.dart';
import '../../widgets/turntile/managed_turntile_screen_item.dart';

class _DelayedImageProxy extends ImageProxy {
  _DelayedImageProxy() : super(manager: ImageMemoryManager());
  final requests = <String, Completer<ui.Image>>{};

  @override
  ui.Image? getCachedImage(String path, int size) => null;

  @override
  Future<ui.Image> requestImage(String path, int size) =>
      (requests[path] = Completer<ui.Image>()).future;

  @override
  Future<ui.Image> requestImageWithPriority(
    String path,
    int size,
    ImageDecodePriority priority,
  ) =>
      (requests[path] = Completer<ui.Image>()).future;

  @override
  void dispose() {}
}

class _CachedImageProxy extends ImageProxy {
  _CachedImageProxy(this.image) : super(manager: ImageMemoryManager());
  final ui.Image image;

  @override
  ui.Image? getCachedImage(String path, int size) => image;

  @override
  Future<ui.Image> requestImage(String path, int size) async => image;

  @override
  Future<ui.Image> requestImageWithPriority(
    String path,
    int size,
    ImageDecodePriority priority,
  ) async =>
      image;

  @override
  void dispose() {}
}

Future<ui.Image> _solidImage() async {
  final recorder = ui.PictureRecorder();
  final canvas = Canvas(recorder);
  canvas.drawRect(const Rect.fromLTWH(0, 0, 2, 2), Paint()..color = Colors.red);
  return recorder.endRecording().toImage(2, 2);
}

double? _currentTileOpacity(WidgetTester tester, Finder root) {
  final fadeFinder = find.descendant(
    of: root,
    matching: find.byType(FadeTransition),
  );
  if (fadeFinder.evaluate().isNotEmpty) {
    return tester.widget<FadeTransition>(fadeFinder.first).opacity.value;
  }
  final opacityFinder = find.descendant(
    of: root,
    matching: find.byType(Opacity),
  );
  if (opacityFinder.evaluate().isNotEmpty) {
    return tester.widget<Opacity>(opacityFinder.first).opacity;
  }
  return 1.0;
}

void main() {
  testWidgets('items built while a list reloads stay visible', (tester) async {
    final layout = StartScreenLayoutManager();
    addTearDown(layout.dispose);
    // A column of items; more of them come into view as the list scrolls.
    Widget items(int count) => ChangeNotifierProvider.value(
      value: layout,
      child: Directionality(
        textDirection: TextDirection.ltr,
        child: Column(
          children: [
            for (var i = 0; i < count; i++)
              ManagedStartScreenItem(
                key: ValueKey(i),
                groupId: 0,
                row: i,
                column: 0,
                width: 10,
                height: 10,
                child: Text('item $i'),
              ),
          ],
        ),
      ),
    );
    Future<void> animate() async {
      for (var i = 0; i < 60; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
    }

    // The first load plays the entrance.
    await tester.pumpWidget(items(2));
    expect(find.text('item 0'), findsNothing);
    layout.playAnimations();
    await animate();
    expect(find.text('item 0'), findsOneWidget);
    expect(find.text('item 1'), findsOneWidget);

    final reload = Completer<void>();
    final replay = layout.replayAfter(reload.future);
    await tester.pumpWidget(items(3));
    expect(find.text('item 0'), findsOneWidget);
    expect(find.text('item 2'), findsOneWidget);

    // Items the reload brings in play the entrance.
    reload.complete();
    await replay;
    await tester.pumpWidget(items(4));
    expect(find.text('item 3'), findsNothing);
    await animate();
    for (var i = 0; i < 4; i++) {
      expect(find.text('item $i'), findsOneWidget);
    }
  });

  testWidgets(
    'an already-revealed ManagedStartScreenItem does not flash on transient readiness drops',
    (tester) async {
      final layout = StartScreenLayoutManager();
      addTearDown(layout.dispose);

      TileRevealController? revealController;

      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: layout,
          child: Directionality(
            textDirection: TextDirection.ltr,
            child: ManagedStartScreenItem(
              groupId: 0,
              row: 0,
              column: 0,
              width: 100,
              height: 100,
              child: Builder(
                builder: (context) {
                  revealController = TileRevealScope.maybeOf(context);
                  return const Text('revealed tile');
                },
              ),
            ),
          ),
        ),
      );

      layout.playAnimations(1.0);
      for (var i = 0; i < 30; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }

      expect(find.text('revealed tile'), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(ManagedStartScreenItem),
          matching: find.byType(FadeTransition),
        ),
        findsNothing,
      );
      expect(revealController, isNotNull);

      // Transient readiness drop after reveal must not re-wrap or reset opacity.
      revealController!.setContentReady(false);
      await tester.pump();
      expect(
        find.descendant(
          of: find.byType(ManagedStartScreenItem),
          matching: find.byType(FadeTransition),
        ),
        findsNothing,
      );

      revealController!.setContentReady(true);
      await tester.pump();
      expect(
        find.descendant(
          of: find.byType(ManagedStartScreenItem),
          matching: find.byType(FadeTransition),
        ),
        findsNothing,
      );
    },
  );

  testWidgets(
    'ManagedStartScreenItem with uncached FastFlipCoverGrid stays at 0.0 until decoded then fades in monotonically once',
    (tester) async {
      final layout = StartScreenLayoutManager();
      final proxy = _DelayedImageProxy();
      addTearDown(layout.dispose);

      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: layout,
          child: Directionality(
            textDirection: TextDirection.ltr,
            child: ManagedStartScreenItem(
              groupId: 0,
              row: 0,
              column: 0,
              width: 120,
              height: 120,
              child: FastFlipCoverGrid(
                paths: const ['cover_a'],
                size: 120,
                name: 'cold_tile',
                colors: [Colors.blue],
                imageProxy: proxy,
              ),
            ),
          ),
        ),
      );

      final itemFinder = find.byType(ManagedStartScreenItem);
      expect(find.byType(FastFlipCoverGrid), findsNothing);

      // Trigger entrance wave: tile mounts FastFlipCoverGrid, which reports
      // uncached readiness=false during didChangeDependencies. Opacity MUST
      // remain strictly 0.0 across frames until the cover finishes decoding.
      layout.playAnimations(1.0);
      for (var i = 0; i < 6; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        expect(find.byType(FastFlipCoverGrid), findsOneWidget);
        expect(_currentTileOpacity(tester, itemFinder), 0.0);
      }

      // Calling startAnimation again while still decoding must not flash.
      tester.state<ManagedStartScreenItemState>(itemFinder).startAnimation();
      await tester.pump(const Duration(milliseconds: 16));
      expect(_currentTileOpacity(tester, itemFinder), 0.0);

      // Finish cover decode and verify exactly one monotonic 0.0 -> 1.0 fade
      // rendered through an attached FadeTransition widget.
      final img = await _solidImage();
      addTearDown(img.dispose);
      proxy.requests['cover_a']!.complete(img);
      await tester.pump();

      final fadeFinder = find.descendant(
        of: itemFinder,
        matching: find.byType(FadeTransition),
      );
      expect(fadeFinder, findsOneWidget);
      var previous = tester.widget<FadeTransition>(fadeFinder).opacity.value;
      expect(previous, 0.0);

      var sawFadeIn = false;
      for (var i = 0; i < 25; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        final current = _currentTileOpacity(tester, itemFinder)!;
        if (fadeFinder.evaluate().isNotEmpty &&
            current > 0.0 &&
            current < 1.0) {
          sawFadeIn = true;
        }
        expect(current, greaterThanOrEqualTo(previous));
        previous = current;
      }

      expect(sawFadeIn, isTrue);
      expect(previous, 1.0);

      // Calling startAnimation again on an already-revealed tile must not
      // reset opacity back to 0.0.
      tester.state<ManagedStartScreenItemState>(itemFinder).startAnimation();
      await tester.pump();
      expect(_currentTileOpacity(tester, itemFinder), 1.0);
    },
  );

  testWidgets(
    'an already-revealed ManagedTurntileScreenItem does not replay on transient readiness drops',
    (tester) async {
      final layout = StartScreenLayoutManager();
      addTearDown(layout.dispose);

      TileRevealController? revealController;

      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: layout,
          child: Directionality(
            textDirection: TextDirection.ltr,
            child: ManagedTurntileScreenItem(
              groupId: 0,
              row: 0,
              column: 0,
              child: Builder(
                builder: (context) {
                  revealController = TileRevealScope.maybeOf(context);
                  return const Text('revealed turntile');
                },
              ),
            ),
          ),
        ),
      );

      layout.playAnimations(1.0);
      for (var i = 0; i < 60; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }

      expect(find.text('revealed turntile'), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(ManagedTurntileScreenItem),
          matching: find.byType(FadeTransition),
        ),
        findsNothing,
      );
      expect(revealController, isNotNull);

      // Transient readiness drop after reveal must not re-wrap or replay.
      revealController!.setContentReady(false);
      await tester.pump();
      expect(
        find.descendant(
          of: find.byType(ManagedTurntileScreenItem),
          matching: find.byType(FadeTransition),
        ),
        findsNothing,
      );

      revealController!.setContentReady(true);
      await tester.pump();
      expect(
        find.descendant(
          of: find.byType(ManagedTurntileScreenItem),
          matching: find.byType(FadeTransition),
        ),
        findsNothing,
      );
    },
  );

  testWidgets(
    'explicit replayAfter resets retained ManagedStartScreenItem during delay then replays 0.0 -> 1.0 once',
    (tester) async {
      final layout = StartScreenLayoutManager();
      addTearDown(layout.dispose);

      Widget buildTile(String label) => ChangeNotifierProvider.value(
        value: layout,
        child: Directionality(
          textDirection: TextDirection.ltr,
          child: ManagedStartScreenItem(
            key: const ValueKey('retained_start_tile'),
            groupId: 0,
            row: 0,
            column: 0,
            width: 100,
            height: 100,
            child: Text(label),
          ),
        ),
      );

      final itemFinder = find.byType(ManagedStartScreenItem);

      await tester.pumpWidget(buildTile('old data'));
      layout.playAnimations(1.0);
      for (var i = 0; i < 30; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      expect(find.text('old data'), findsOneWidget);
      expect(_currentTileOpacity(tester, itemFinder), 1.0);

      // Start explicit reload: retained tile must remain visible while loading.
      final reload = Completer<void>();
      final replay = layout.replayAfter(reload.future);
      await tester.pumpWidget(buildTile('old data'));
      expect(find.text('old data'), findsOneWidget);
      expect(_currentTileOpacity(tester, itemFinder), 1.0);

      // Complete reload with new data: before gridAnimationDelay expires,
      // the retained tile must be reset/hidden instead of snapping new data at 1.0.
      reload.complete();
      await replay;
      await tester.pumpWidget(buildTile('new data'));
      expect(find.text('new data'), findsNothing);

      // Wait for gridAnimationDelay (50ms) and wave sweep to trigger replay.
      await tester.pump(const Duration(milliseconds: 60));
      var sawFadeIn = false;
      var previous = 0.0;
      for (var i = 0; i < 40; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        if (find.text('new data').evaluate().isNotEmpty) {
          final current = _currentTileOpacity(tester, itemFinder)!;
          if (current > 0.0 && current < 1.0) {
            sawFadeIn = true;
          }
          expect(current, greaterThanOrEqualTo(previous));
          previous = current;
        }
      }
      expect(sawFadeIn, isTrue);
      expect(find.text('new data'), findsOneWidget);
      expect(_currentTileOpacity(tester, itemFinder), 1.0);

      // Duplicate startAnimation without resetAnimations must still be ignored.
      tester.state<ManagedStartScreenItemState>(itemFinder).startAnimation();
      await tester.pump();
      expect(_currentTileOpacity(tester, itemFinder), 1.0);
    },
  );

  testWidgets(
    'explicit replayAfter resets retained ManagedTurntileScreenItem to 0.0 during delay then replays 0.0 -> 1.0 once',
    (tester) async {
      final layout = StartScreenLayoutManager();
      addTearDown(layout.dispose);

      Widget buildTile(String label) => ChangeNotifierProvider.value(
        value: layout,
        child: Directionality(
          textDirection: TextDirection.ltr,
          child: ManagedTurntileScreenItem(
            key: const ValueKey('retained_turntile'),
            groupId: 0,
            row: 0,
            column: 0,
            child: Text(label),
          ),
        ),
      );

      final itemFinder = find.byType(ManagedTurntileScreenItem);

      await tester.pumpWidget(buildTile('old turntile'));
      layout.playAnimations(1.0);
      for (var i = 0; i < 60; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      expect(find.text('old turntile'), findsOneWidget);
      expect(_currentTileOpacity(tester, itemFinder), 1.0);

      // Start explicit reload: retained tile must remain visible while loading.
      final reload = Completer<void>();
      final replay = layout.replayAfter(reload.future);
      await tester.pumpWidget(buildTile('old turntile'));
      expect(find.text('old turntile'), findsOneWidget);
      expect(_currentTileOpacity(tester, itemFinder), 1.0);

      // Complete reload with new data: before gridAnimationDelay expires,
      // the retained turntile must be reset to opacity 0.0.
      reload.complete();
      await replay;
      await tester.pumpWidget(buildTile('new turntile'));
      expect(_currentTileOpacity(tester, itemFinder), 0.0);

      // Wait for gridAnimationDelay (50ms) and wave sweep to trigger replay.
      await tester.pump(const Duration(milliseconds: 60));
      var sawFadeIn = false;
      var previous = _currentTileOpacity(tester, itemFinder)!;
      expect(previous, 0.0);
      for (var i = 0; i < 70; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        final current = _currentTileOpacity(tester, itemFinder)!;
        if (current > 0.0 && current < 1.0) {
          sawFadeIn = true;
        }
        expect(current, greaterThanOrEqualTo(previous));
        previous = current;
      }
      expect(sawFadeIn, isTrue);
      expect(find.text('new turntile'), findsOneWidget);
      expect(_currentTileOpacity(tester, itemFinder), 1.0);

      // Duplicate startAnimation without resetAnimations must still be ignored.
      tester.state<ManagedTurntileScreenItemState>(itemFinder).startAnimation();
      await tester.pump();
      expect(_currentTileOpacity(tester, itemFinder), 1.0);
    },
  );

  testWidgets(
    'plain ManagedStartScreenItem attaches FadeTransition at 0.0 on first frame and fades smoothly to 1.0',
    (tester) async {
      final layout = StartScreenLayoutManager();
      addTearDown(layout.dispose);

      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: layout,
          child: const Directionality(
            textDirection: TextDirection.ltr,
            child: ManagedStartScreenItem(
              groupId: 0,
              row: 0,
              column: 0,
              width: 100,
              height: 100,
              child: Text('plain link tile'),
            ),
          ),
        ),
      );

      final itemFinder = find.byType(ManagedStartScreenItem);
      final fadeFinder = find.descendant(
        of: itemFinder,
        matching: find.byType(FadeTransition),
      );

      expect(find.text('plain link tile'), findsNothing);

      tester.state<ManagedStartScreenItemState>(itemFinder).startAnimation();
      await tester.pump();

      expect(find.text('plain link tile'), findsOneWidget);
      expect(fadeFinder, findsOneWidget);
      expect(tester.widget<FadeTransition>(fadeFinder).opacity.value, 0.0);

      // First tick anchors the AnimationController ticker clock at t=0.
      await tester.pump(const Duration(milliseconds: 16));
      await tester.pump(const Duration(milliseconds: 150));
      expect(fadeFinder, findsOneWidget);
      final midOpacity =
          tester.widget<FadeTransition>(fadeFinder).opacity.value;
      expect(midOpacity, greaterThan(0.0));
      expect(midOpacity, lessThan(1.0));

      await tester.pump(const Duration(milliseconds: 200));
      expect(_currentTileOpacity(tester, itemFinder), 1.0);
    },
  );

  testWidgets(
    'ManagedStartScreenItem with cached FastFlipCoverGrid attaches FadeTransition at 0.0 and fades smoothly to 1.0',
    (tester) async {
      final layout = StartScreenLayoutManager();
      final img = await _solidImage();
      addTearDown(img.dispose);
      final proxy = _CachedImageProxy(img);
      addTearDown(layout.dispose);

      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: layout,
          child: Directionality(
            textDirection: TextDirection.ltr,
            child: ManagedStartScreenItem(
              groupId: 0,
              row: 0,
              column: 0,
              width: 120,
              height: 120,
              child: FastFlipCoverGrid(
                paths: const ['cached_cover'],
                size: 120,
                name: 'warm_tile',
                colors: [Colors.blue],
                imageProxy: proxy,
              ),
            ),
          ),
        ),
      );

      final itemFinder = find.byType(ManagedStartScreenItem);
      final fadeFinder = find.descendant(
        of: itemFinder,
        matching: find.byType(FadeTransition),
      );

      expect(find.byType(FastFlipCoverGrid), findsNothing);

      tester.state<ManagedStartScreenItemState>(itemFinder).startAnimation();
      await tester.pump();

      expect(find.byType(FastFlipCoverGrid), findsOneWidget);
      expect(fadeFinder, findsOneWidget);
      expect(tester.widget<FadeTransition>(fadeFinder).opacity.value, 0.0);

      // First tick anchors the AnimationController ticker clock at t=0.
      await tester.pump(const Duration(milliseconds: 16));
      await tester.pump(const Duration(milliseconds: 150));
      expect(fadeFinder, findsOneWidget);
      final midOpacity =
          tester.widget<FadeTransition>(fadeFinder).opacity.value;
      expect(midOpacity, greaterThan(0.0));
      expect(midOpacity, lessThan(1.0));

      await tester.pump(const Duration(milliseconds: 200));
      expect(_currentTileOpacity(tester, itemFinder), 1.0);
    },
  );
}
