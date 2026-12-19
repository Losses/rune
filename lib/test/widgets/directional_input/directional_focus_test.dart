import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../../l10n/app_localizations.dart';
import '../../../utils/platform.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/directional_input/directional_focus.dart';
import '../../../utils/router/router_aware_flyout_controller.dart';
import '../../../widgets/directional_input/directional_input_scope.dart';
import '../../../widgets/directional_input/directional_menu_flyout_sub_item.dart';

Widget _app(Widget home) => FluentApp(
  localizationsDelegates: AppLocalizations.localizationsDelegates,
  supportedLocales: AppLocalizations.supportedLocales,
  builder: (context, child) => DirectionalInputScope(child: child!),
  home: ScaffoldPage(content: home),
);

bool _focused(WidgetTester tester, String label) => tester
    .widget<Button>(find.widgetWithText(Button, label))
    .focusNode!
    .hasPrimaryFocus;

Widget _button(String label, VoidCallback onPressed) => Button(
  focusNode: FocusNode(debugLabel: label),
  onPressed: onPressed,
  child: Text(label),
);

/// Opens a dialog the way a menu item does: it lets go of the focus first, so
/// the page under the dialog no longer knows which control had it.
void _open(BuildContext context, List<Widget> Function(VoidCallback) controls) {
  FocusManager.instance.primaryFocus?.unfocus();
  $showModal<void>(
    context,
    (context, close) => ContentDialog(
      content: Builder(
        builder: (context) => Column(
          mainAxisSize: MainAxisSize.min,
          children: controls(() => close(null)),
        ),
      ),
    ),
  );
}

/// A page in a navigator of its own, with playback controls under it, as in
/// the shell of the app.
Widget _shell({required Widget page, required Widget playback}) => _app(
  Column(
    children: [
      Expanded(
        child: DirectionalRegion(
          region: ShellRegion.content,
          child: Navigator(
            onGenerateRoute: (settings) =>
                PageRouteBuilder<void>(pageBuilder: (context, _, _) => page),
          ),
        ),
      ),
      DirectionalRegion(region: ShellRegion.playback, child: playback),
    ],
  ),
);

/// Whether the menu item that shows [label] has the focus.
bool itemFocused(String label) {
  final focus = FocusManager.instance.primaryFocus?.context;
  if (focus == null) return false;
  return find
      .descendant(of: find.byWidget(focus.widget), matching: find.text(label))
      .evaluate()
      .isNotEmpty;
}

void main() {
  tearDown(() => debugIsTvOS = null);

  testWidgets('each layer that closes returns the focus to the control that '
      'opened it', (tester) async {
    debugIsTvOS = true;
    await tester.pumpWidget(
      _app(
        Builder(
          builder: (context) => Column(
            children: [
              _button('First', () {}),
              _button(
                'Open menu',
                () => _open(
                  context,
                  (closeMenu) => [
                    _button('Play', () {}),
                    Builder(
                      builder: (context) => _button(
                        'Remove',
                        () => _open(
                          context,
                          (closeConfirm) => [_button('Keep', closeConfirm)],
                        ),
                      ),
                    ),
                    _button('Close menu', closeMenu),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    expect(_focused(tester, 'Open menu'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Play'), isTrue);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    expect(_focused(tester, 'Remove'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Keep'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(find.text('Keep'), findsNothing);
    expect(_focused(tester, 'Remove'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(find.text('Play'), findsNothing);
    expect(_focused(tester, 'Open menu'), isTrue);
  });

  testWidgets('a row that is deleted hands the focus to the row nearest to '
      'where it was', (tester) async {
    debugIsTvOS = true;
    final rows = ['One', 'Two', 'Three', 'Four'];
    await tester.pumpWidget(
      _app(
        StatefulBuilder(
          builder: (context, setState) => Column(
            children: [
              for (final row in rows)
                KeyedSubtree(
                  key: ValueKey(row),
                  child: _button(row, () => setState(() => rows.remove(row))),
                ),
            ],
          ),
        ),
      ),
    );
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    expect(_focused(tester, 'Three'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(find.text('Three'), findsNothing);
    expect(_focused(tester, 'Four'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Two'), isTrue);
  });

  group('the focus stays in', () {
    Future<void> shell(WidgetTester tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(
        _shell(
          page: Center(child: _button('Track', () {})),
          playback: _button('Play', () {}),
        ),
      );
      await tester.pump();
      expect(_focused(tester, 'Track'), isTrue);
    }

    testWidgets('a dialog shown by the navigator of the page', (tester) async {
      await shell(tester);
      final page = tester.element(find.text('Track'));
      showDialog<void>(
        context: page,
        useRootNavigator: false,
        builder: (context) => ContentDialog(
          actions: [_button('Close', () => Navigator.of(context).pop())],
        ),
      );
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Close'), isTrue);

      for (final key in [
        LogicalKeyboardKey.arrowDown,
        LogicalKeyboardKey.arrowUp,
        LogicalKeyboardKey.arrowLeft,
        LogicalKeyboardKey.arrowRight,
      ]) {
        await tester.sendKeyEvent(key);
        await tester.pumpAndSettle();
        expect(_focused(tester, 'Close'), isTrue, reason: '$key');
      }
    });

    testWidgets('a menu shown by the navigator of the page, and its '
        'sub-menu', (tester) async {
      debugIsTvOS = true;
      final controller = RouterAwareFlyoutController();
      addTearDown(controller.dispose);
      await tester.pumpWidget(
        _shell(
          page: Center(
            child: FlyoutTarget(
              controller: controller.controller,
              child: _button('Track', () {}),
            ),
          ),
          playback: _button('Play', () {}),
        ),
      );
      await tester.pump();
      controller.showFlyout<void>(
        builder: (context) => MenuFlyout(
          items: [
            MenuFlyoutItem(text: const Text('Queue'), onPressed: () {}),
            DirectionalMenuFlyoutSubItem(
              text: const Text('Add to'),
              items: (context) => [
                MenuFlyoutItem(text: const Text('Mix'), onPressed: () {}),
              ],
            ),
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(itemFocused('Queue'), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pumpAndSettle();
      expect(itemFocused('Add to'), isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Play'), isFalse);
      expect(itemFocused('Add to'), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(itemFocused('Mix'), isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Play'), isFalse);
    });

    testWidgets('a layer that is put over the page without a route', (
      tester,
    ) async {
      await shell(tester);
      final page = tester.element(find.text('Track'));
      final item = FocusNode(debugLabel: 'item');
      addTearDown(item.dispose);
      final layer = OverlayEntry(
        builder: (context) => Align(
          alignment: Alignment.topCenter,
          child: FocusScope(
            child: Button(
              focusNode: item,
              onPressed: () {},
              child: const Text('Item'),
            ),
          ),
        ),
      );
      addTearDown(() {
        layer.remove();
        layer.dispose();
      });
      Navigator.of(page).overlay!.insert(layer);
      await tester.pump();
      item.requestFocus();
      // The page under the layer gets its chance to take the focus back in
      // the frames that follow.
      await tester.pumpAndSettle();
      expect(item.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pumpAndSettle();
      expect(item.hasPrimaryFocus, isTrue);
      expect(_focused(tester, 'Play'), isFalse);
    });

    testWidgets('a layer that is put over the app without a route, while a '
        'page under a dialog still cannot take it', (tester) async {
      await shell(tester);
      final page = tester.element(find.text('Track'));
      final track = tester
          .widget<Button>(find.widgetWithText(Button, 'Track'))
          .focusNode!;
      final item = FocusNode(debugLabel: 'item');
      addTearDown(item.dispose);
      final layer = OverlayEntry(
        builder: (context) => Align(
          alignment: Alignment.topCenter,
          child: Button(
            focusNode: item,
            onPressed: () {},
            child: const Text('Item'),
          ),
        ),
      );
      addTearDown(() {
        layer.remove();
        layer.dispose();
      });
      // The overlay of the app, as the suggestions of a text box use.
      Overlay.of(page, rootOverlay: true).insert(layer);
      await tester.pump();
      item.requestFocus();
      await tester.pumpAndSettle();
      expect(item.hasPrimaryFocus, isTrue);

      showDialog<void>(
        context: page,
        builder: (context) => ContentDialog(
          actions: [_button('Close', () => Navigator.of(context).pop())],
        ),
      );
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Close'), isTrue);
      track.requestFocus();
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Close'), isTrue);
    });
  });

  testWidgets('the suggestions of a text box stay open and can be gone '
      'through', (tester) async {
    debugIsTvOS = true;
    final box = FocusNode(debugLabel: 'box');
    addTearDown(box.dispose);
    final highlighted = <String>[];
    await tester.pumpWidget(
      _shell(
        page: Align(
          alignment: Alignment.topCenter,
          child: SizedBox(
            width: 300,
            child: AutoSuggestBox<String>(
              focusNode: box,
              items: [
                for (final label in ['Alpha', 'Alto'])
                  AutoSuggestBoxItem<String>(
                    value: label,
                    label: label,
                    onFocusChange: (focused) {
                      if (focused) highlighted.add(label);
                    },
                  ),
              ],
            ),
          ),
        ),
        playback: _button('Play', () {}),
      ),
    );
    await tester.pump();
    expect(box.hasPrimaryFocus, isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pump();
    tester.testTextInput.enterText('Al');
    await tester.pumpAndSettle();
    expect(find.text('Alpha'), findsOneWidget);
    expect(box.hasPrimaryFocus, isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pumpAndSettle();
    expect(highlighted, ['Alpha']);
    expect(find.text('Alpha'), findsWidgets);
    expect(box.hasPrimaryFocus, isTrue);
  });

  testWidgets('a direction that does not join two parts of the shell leads '
      'to neither', (tester) async {
    debugIsTvOS = true;
    await tester.pumpWidget(
      _shell(
        // To the right of the playback controls, and above them.
        page: Align(
          alignment: Alignment.centerRight,
          child: _button('Track', () {}),
        ),
        playback: Align(
          alignment: Alignment.centerLeft,
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [_button('Play', () {}), _button('Next', () {})],
          ),
        ),
      ),
    );
    await tester.pump();
    expect(_focused(tester, 'Track'), isTrue);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Track'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Next'), isTrue);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Next'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Play'), isTrue);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Play'), isTrue);
  });

  testWidgets('the direction opposite to the one that left a page leads back '
      'to the control that was left', (tester) async {
    debugIsTvOS = true;
    await tester.pumpWidget(
      _shell(
        page: Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [_button('Near', () {}), _button('Far', () {})],
        ),
        // Under Near, and far to the side of Far.
        playback: Align(
          alignment: Alignment.centerLeft,
          child: _button('Play', () {}),
        ),
      ),
    );
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await tester.pump();
    expect(_focused(tester, 'Far'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    expect(_focused(tester, 'Play'), isTrue);

    // A direction with nothing that way does not lose the way back.
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await tester.pump();
    expect(_focused(tester, 'Play'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.pump();
    expect(_focused(tester, 'Far'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await tester.pump();
    expect(_focused(tester, 'Far'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    expect(_focused(tester, 'Play'), isTrue);
  });

  testWidgets('the control that was left is forgotten once the focus has '
      'been elsewhere', (tester) async {
    debugIsTvOS = true;
    await tester.pumpWidget(
      _shell(
        page: Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [_button('Near', () {}), _button('Far', () {})],
        ),
        playback: Align(
          alignment: Alignment.centerLeft,
          child: _button('Play', () {}),
        ),
      ),
    );
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    expect(_focused(tester, 'Play'), isTrue);

    // The focus goes away and comes back by other means than the remote, as
    // when a dialog opens and closes.
    final play = FocusManager.instance.primaryFocus!;
    tester
        .widget<Button>(find.widgetWithText(Button, 'Near'))
        .focusNode!
        .requestFocus();
    await tester.pump();
    play.requestFocus();
    await tester.pump();
    expect(_focused(tester, 'Play'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.pump();
    expect(_focused(tester, 'Near'), isTrue);
  });

  group('the control a dialog starts on', () {
    Widget marked() => _app(
      DirectionalInitialFocus(
        child: Button(onPressed: () {}, child: const Text('Keep')),
      ),
    );

    final marker = find.descendant(
      of: find.byType(DirectionalInitialFocus),
      matching: find.ancestor(
        of: find.byType(Button),
        matching: find.byType(Focus),
      ),
    );

    testWidgets('is marked with a remote', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(marked());
      expect(marker, findsOneWidget);
    });

    testWidgets('is the control itself without one', (tester) async {
      await tester.pumpWidget(marked());
      expect(marker, findsNothing);
    });
  });

  testWidgets('a screen with nothing to focus is searched once, and again '
      'when its controls change', (tester) async {
    debugIsTvOS = true;
    var loaded = false;
    late StateSetter setState;
    await tester.pumpWidget(
      _app(
        StatefulBuilder(
          builder: (context, set) {
            setState = set;
            return Column(
              children: [
                // Keeps frames coming, as a visualizer does.
                const ProgressRing(),
                if (loaded) _button('Retry', () {}),
              ],
            );
          },
        ),
      ),
    );
    await tester.pump();
    final searched = DirectionalInputScope.debugFocusSearches;
    for (var frame = 0; frame < 30; frame++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    expect(DirectionalInputScope.debugFocusSearches, searched);

    setState(() => loaded = true);
    await tester.pump();
    await tester.pump();
    expect(_focused(tester, 'Retry'), isTrue);
  });
}
