import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../widgets/router/no_effect_page_route.dart';
import '../../widgets/router/router_modal_barrier_fix.dart';
import '../../widgets/router/rune_stack.dart';
import '../../widgets/rune_clickable.dart';

void main() {
  testWidgets('a library page shares the header and player with assistive '
      'technology, while dialogs still isolate their content', (tester) async {
    var taps = 0;
    Widget control(String label, Alignment alignment) => Align(
      alignment: alignment,
      child: Semantics(
        container: true,
        label: label,
        button: true,
        onTap: () => taps++,
        child: const SizedBox.square(dimension: 48),
      ),
    );
    await tester.pumpWidget(
      FluentApp(
        home: RuneStack(
          children: [
            control('Play', Alignment.bottomCenter),
            control('History', Alignment.topCenter),
            Navigator(
              onGenerateRoute: (settings) => RuneContentPageRoute<void>(
                settings: settings,
                builder: (_) => const Center(child: Text('Listening')),
              ),
            ),
          ],
        ),
      ),
    );
    await tester.pumpAndSettle();
    for (final root in [false, true]) {
      for (final label in ['History', 'Play']) {
        final target = find.semantics.byLabel(label);
        expect(target.evaluate(), hasLength(1));
        tester.semantics.tap(target);
      }
      expect(find.semantics.byLabel('Listening').evaluate(), hasLength(1));
      final dialog = showDialog<void>(
        context: tester.element(find.text('Listening')),
        useRootNavigator: root,
        builder: (_) => const ContentDialog(content: Text('Choose a period')),
      );
      await tester.pumpAndSettle();
      expect(
        find.semantics.byLabel('Choose a period').evaluate(),
        hasLength(1),
      );
      for (final label in ['History', 'Play', 'Listening']) {
        expect(find.semantics.byLabel(label).evaluate(), isEmpty);
      }
      Navigator.of(tester.element(find.text('Choose a period'))).pop();
      await tester.pumpAndSettle();
      await dialog;
    }
    expect(taps, 4);
  });

  testWidgets(
    'an ordinary page leaves clicks in the playback margin to the control',
    (tester) async {
      var presses = 0;
      await tester.pumpWidget(
        FluentApp(
          home: RuneStack(
            children: [
              Align(
                alignment: Alignment.bottomCenter,
                child: RuneClickable(
                  onPressed: () => presses++,
                  child: const Icon(FluentIcons.pause),
                ),
              ),
              const RouterModalBarrierFix(SizedBox.expand()),
            ],
          ),
        ),
      );

      final button = find.byType(RuneClickable);
      await tester.tap(
        button,
        kind: PointerDeviceKind.mouse,
        buttons: kSecondaryMouseButton,
      );
      expect(presses, 0);
      await tester.tap(button, kind: PointerDeviceKind.mouse);
      expect(presses, 1);
    },
  );

  testWidgets('page margins block hits and a dialog still covers the page', (
    tester,
  ) async {
    var backgroundHits = 0;
    var pageTaps = 0;
    await tester.pumpWidget(
      FluentApp(
        home: Stack(
          children: [
            Listener(
              onPointerDown: (_) => backgroundHits++,
              behavior: HitTestBehavior.opaque,
              child: const SizedBox.expand(),
            ),
            RouterModalBarrierFix(
              Button(
                onPressed: () => pageTaps++,
                child: const Text('Page action'),
              ),
            ),
          ],
        ),
      ),
    );

    final page = find.byType(RouterModalBarrierFix);
    await tester.tapAt(tester.getCenter(page));
    expect(backgroundHits, 0);
    expect(pageTaps, 0);

    final button = find.text('Page action');
    final point = tester.getCenter(button);
    await tester.tapAt(point);
    expect(pageTaps, 1);

    final dialog = showDialog<void>(
      context: tester.element(button),
      barrierDismissible: true,
      builder: (_) => const ContentDialog(content: Text('Dialog')),
    );
    await tester.pumpAndSettle();
    expect(find.text('Dialog'), findsOneWidget);
    await tester.tapAt(point);
    await tester.pumpAndSettle();
    expect(find.text('Dialog'), findsNothing);
    expect(pageTaps, 1);
    expect(backgroundHits, 0);
    await dialog;
  });
}
