import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../widgets/start_screen/managed_start_screen_item.dart';
import '../../widgets/start_screen/providers/start_screen_layout_manager.dart';
import '../../widgets/tile/utils/tile_reveal_scope.dart';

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
}
