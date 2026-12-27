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

      // Finish cover decode and verify exactly one monotonic 0.0 -> 1.0 fade.
      final img = await _solidImage();
      addTearDown(img.dispose);
      proxy.requests['cover_a']!.complete(img);
      await tester.pump();

      var previous = _currentTileOpacity(tester, itemFinder)!;
      expect(previous, 0.0);

      for (var i = 0; i < 25; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        final current = _currentTileOpacity(tester, itemFinder)!;
        expect(current, greaterThanOrEqualTo(previous));
        previous = current;
      }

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
}
