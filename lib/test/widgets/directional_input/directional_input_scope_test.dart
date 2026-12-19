import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../../l10n/app_localizations.dart';
import '../../../utils/dialogs/information/confirm.dart';
import '../../../utils/platform.dart';
import '../../../utils/router/navigation.dart';
import '../../../utils/router/router_aware_flyout_controller.dart';
import '../../../widgets/directional_input/directional_focus.dart';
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

void main() {
  tearDown(() => debugIsTvOS = null);

  testWidgets('draws the focused control as focused before any key', (
    tester,
  ) async {
    debugIsTvOS = true;
    await tester.pumpWidget(
      _app(Button(onPressed: () {}, child: const Text('A'))),
    );
    await tester.pumpAndSettle();

    expect(FocusManager.instance.highlightMode, FocusHighlightMode.traditional);

    await tester.tap(find.text('A'));
    await tester.pumpAndSettle();
    expect(FocusManager.instance.highlightMode, FocusHighlightMode.traditional);

    await tester.pumpWidget(const SizedBox());
    expect(
      FocusManager.instance.highlightStrategy,
      FocusHighlightStrategy.automatic,
    );
  });

  testWidgets('gives Play/Pause to the music once a press, also in a dialog', (
    tester,
  ) async {
    debugIsTvOS = true;
    var presses = 0;
    await tester.pumpWidget(
      FluentApp(
        builder: (context, child) => DirectionalInputScope(
          onPlayPause: (_) {
            presses += 1;
            return true;
          },
          child: child!,
        ),
        home: Shortcuts(
          shortcuts: const {
            SingleActivator(LogicalKeyboardKey.mediaPlayPause):
                DoNothingAndStopPropagationIntent(),
          },
          child: Button(onPressed: () {}, child: const Text('A')),
        ),
      ),
    );
    await tester.pumpAndSettle();

    await tester.sendKeyDownEvent(LogicalKeyboardKey.mediaPlayPause);
    await tester.sendKeyRepeatEvent(LogicalKeyboardKey.mediaPlayPause);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.mediaPlayPause);

    expect(presses, 1);
  });

  testWidgets('does not take a Play/Pause that had nothing to play', (
    tester,
  ) async {
    debugIsTvOS = true;
    var ready = false;
    var presses = 0;
    await tester.pumpWidget(
      FluentApp(
        builder: (context, child) => DirectionalInputScope(
          onPlayPause: (_) {
            presses += 1;
            return ready;
          },
          child: child!,
        ),
        home: Button(onPressed: () {}, child: const Text('A')),
      ),
    );
    await tester.pumpAndSettle();

    expect(
      await tester.sendKeyDownEvent(LogicalKeyboardKey.mediaPlayPause),
      isFalse,
    );
    // The rest of a press is reported as its start was, whatever has become
    // ready meanwhile.
    ready = true;
    expect(
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.mediaPlayPause),
      isFalse,
    );
    expect(
      await tester.sendKeyUpEvent(LogicalKeyboardKey.mediaPlayPause),
      isFalse,
    );
    expect(presses, 1);

    expect(
      await tester.sendKeyDownEvent(LogicalKeyboardKey.mediaPlayPause),
      isTrue,
    );
    expect(
      await tester.sendKeyUpEvent(LogicalKeyboardKey.mediaPlayPause),
      isTrue,
    );
    expect(presses, 2);
  });

  testWidgets('leaves Play/Pause to the player while the app is not in the '
      'foreground', (tester) async {
    debugIsTvOS = true;
    addTearDown(
      () => tester.binding.handleAppLifecycleStateChanged(
        AppLifecycleState.resumed,
      ),
    );
    var presses = 0;
    await tester.pumpWidget(
      FluentApp(
        builder: (context, child) => DirectionalInputScope(
          onPlayPause: (_) {
            presses += 1;
            return true;
          },
          child: child!,
        ),
        home: Button(onPressed: () {}, child: const Text('A')),
      ),
    );
    await tester.pumpAndSettle();

    // Under Control Center, and in the background: the command that toggles
    // the music from there arrives as the same key.
    for (final state in [
      AppLifecycleState.inactive,
      AppLifecycleState.paused,
    ]) {
      tester.binding.handleAppLifecycleStateChanged(state);
      final handled = await tester.sendKeyEvent(
        LogicalKeyboardKey.mediaPlayPause,
      );
      expect(handled, isFalse, reason: '$state');
      expect(presses, 0, reason: '$state');
    }

    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.sendKeyEvent(LogicalKeyboardKey.mediaPlayPause);
    expect(presses, 1);
  });

  testWidgets('gives back what it took when it goes, whatever the device is '
      'said to be by then', (tester) async {
    debugIsTvOS = true;
    var presses = 0;
    FocusManager.instance.highlightStrategy =
        FocusHighlightStrategy.alwaysTouch;
    await tester.pumpWidget(
      FluentApp(
        builder: (context, child) => DirectionalInputScope(
          onPlayPause: (_) {
            presses += 1;
            return true;
          },
          child: child!,
        ),
        home: Button(onPressed: () {}, child: const Text('A')),
      ),
    );
    await tester.pumpAndSettle();
    expect(
      FocusManager.instance.highlightStrategy,
      FocusHighlightStrategy.alwaysTraditional,
    );

    debugIsTvOS = null;
    await tester.pumpWidget(const SizedBox());
    expect(
      FocusManager.instance.highlightStrategy,
      FocusHighlightStrategy.alwaysTouch,
    );
    final handled = await tester.sendKeyEvent(
      LogicalKeyboardKey.mediaPlayPause,
    );
    expect(handled, isFalse);
    expect(presses, 0);
  });

  group('a text field', () {
    late FocusNode field;
    late FocusNode above;
    late FocusNode below;
    late FocusNode beside;

    setUp(() {
      field = FocusNode(debugLabel: 'field');
      above = FocusNode(debugLabel: 'above');
      below = FocusNode(debugLabel: 'below');
      beside = FocusNode(debugLabel: 'beside');
      // Registered here so that they run before the binding lets go of the
      // focus manager.
      addTearDown(field.dispose);
      addTearDown(above.dispose);
      addTearDown(below.dispose);
      addTearDown(beside.dispose);
    });

    Widget form({int? maxLines = 1, VoidCallback? onEditingComplete}) => _app(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Button(focusNode: above, onPressed: () {}, child: const Text('A')),
          Row(
            children: [
              SizedBox(
                width: 200,
                child: TextBox(
                  focusNode: field,
                  maxLines: maxLines,
                  onEditingComplete: onEditingComplete,
                ),
              ),
              Button(
                focusNode: beside,
                onPressed: () {},
                child: const Text('R'),
              ),
            ],
          ),
          Button(focusNode: below, onPressed: () {}, child: const Text('B')),
        ],
      ),
    );

    testWidgets('is left in every direction with a remote', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      expect(above.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(below.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(beside.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(above.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isFalse);
    });

    testWidgets('of several lines is left the same way', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form(maxLines: 3));
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(below.hasPrimaryFocus, isTrue);
    });

    testWidgets('is edited after Select and keeps the focus after Done', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isTrue);
      expect(tester.testTextInput.isVisible, isTrue);

      tester.testTextInput.enterText('host');
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isFalse);
      expect(find.text('host'), findsOneWidget);
    });

    testWidgets('is edited when the Select that asked is let go, and no '
        'other key', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);

      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyA);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isFalse);

      final shown = <MethodCall>[];
      tester.testTextInput.log.clear();
      await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      shown.addAll(
        tester.testTextInput.log.where(
          (call) => call.method == 'TextInput.setClient',
        ),
      );
      expect(tester.testTextInput.hasAnyClients, isTrue);
      expect(shown, hasLength(1));
    });

    testWidgets('is not edited by a release that comes after the focus has '
        'moved', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();

      await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
      below.requestFocus();
      await tester.pump();
      focusWithoutKeyboard(field);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);

      await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isFalse);
    });

    int caret(WidgetTester tester) => tester
        .state<EditableTextState>(find.byType(EditableText))
        .textEditingValue
        .selection
        .baseOffset;

    testWidgets('keeps the arrow keys for the caret while it is edited, and '
        'Back ends the editing', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isTrue);
      tester.testTextInput.enterText('host');
      await tester.pump();
      expect(caret(tester), 4);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(caret(tester), 2);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(caret(tester), 3);
      expect(field.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isTrue);

      await tester.sendKeyEvent(
        LogicalKeyboardKey.goBack,
        platform: 'web',
        physicalKey: PhysicalKeyboardKey.browserBack,
      );
      await tester.pump();
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isFalse);

      // Not edited any more: the directions leave it again.
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(beside.hasPrimaryFocus, isTrue);
    });

    testWidgets('is left by a direction its caret cannot follow while it is '
        'edited', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form(maxLines: 3));
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      tester.testTextInput.enterText('a\nb');
      await tester.pump();
      expect(caret(tester), 3);

      // To the line above, then to its start.
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(caret(tester), 1);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(caret(tester), 0);
      expect(field.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(above.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isFalse);
    });

    testWidgets('that keeps the focus when its editing is finished is not '
        'held on to', (tester) async {
      debugIsTvOS = true;
      var completed = 0;
      await tester.pumpWidget(form(onEditingComplete: () => completed += 1));
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isTrue);

      // The field tells its owner, and neither gives the focus up. Nothing
      // says whether the keyboard is still there.
      tester.testTextInput.enterText('host');
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      await tester.pump();
      expect(completed, 1);
      expect(field.hasPrimaryFocus, isTrue);

      // Select asks for the keyboard again.
      tester.testTextInput.log.clear();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(
        tester.testTextInput.log.map((call) => call.method),
        contains('TextInput.show'),
      );

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(below.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isFalse);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isTrue);
    });

    testWidgets('is no longer taken to be edited, or about to be, once the '
        'app has left the foreground', (tester) async {
      debugIsTvOS = true;
      addTearDown(
        () => tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        ),
      );
      await tester.pumpWidget(form(onEditingComplete: () {}));
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();

      // The release of the key is lost with the foreground.
      await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      tester.testTextInput.enterText('host');
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isTrue);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);

      // A direction is for the focus again, and not for the caret. Nothing is
      // to the left of the field.
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(caret(tester), 4);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(above.hasPrimaryFocus, isTrue);
    });

    testWidgets('keeps the caret keys without a remote', (tester) async {
      await tester.pumpWidget(form());
      await tester.pump();
      expect(above.hasPrimaryFocus, isFalse);

      field.requestFocus();
      await tester.pump();
      expect(tester.testTextInput.hasAnyClients, isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(field.hasPrimaryFocus, isTrue);
    });
  });

  testWidgets('a control that is replaced hands the focus to the first one', (
    tester,
  ) async {
    debugIsTvOS = true;
    // Its owner outlives the button, as a State that shows it only at times.
    final kept = FocusNode(debugLabel: 'kept');
    addTearDown(kept.dispose);
    var replaced = false;
    await tester.pumpWidget(
      _app(
        StatefulBuilder(
          builder: (context, setState) => Column(
            children: [
              if (replaced)
                Button(
                  focusNode: FocusNode(),
                  onPressed: () {},
                  child: const Text('After'),
                )
              else
                Button(
                  focusNode: kept,
                  onPressed: () => setState(() => replaced = true),
                  child: const Text('Before'),
                ),
            ],
          ),
        ),
      ),
    );
    await tester.pump();
    expect(kept.hasPrimaryFocus, isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'After'), isTrue);
  });

  testWidgets('a page with nothing to focus leaves the controls of the page '
      'under it alone, which was never laid out', (tester) async {
    debugIsTvOS = true;
    // Both routes are built in one frame, so the lower one is kept without
    // ever being laid out.
    await tester.pumpWidget(
      FluentApp(
        builder: (context, child) => DirectionalInputScope(child: child!),
        initialRoute: '/loading',
        onGenerateRoute: (settings) => PageRouteBuilder<void>(
          settings: settings,
          pageBuilder: (context, _, _) => settings.name == '/'
              // Two controls are put in reading order, which reads where
              // they are. One alone is not.
              ? Column(
                  children: [
                    Button(
                      focusNode: FocusNode(debugLabel: 'Under'),
                      onPressed: () {},
                      child: const Text('Under'),
                    ),
                    Button(onPressed: () {}, child: const Text('Beside it')),
                  ],
                )
              : const Text('Loading'),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Loading'), findsOneWidget);
    final under = tester
        .widget<Button>(
          find.widgetWithText(Button, 'Under', skipOffstage: false),
        )
        .focusNode!;
    expect(under.context, isNotNull);
    expect(focusRectOf(under), isNull);
    expect(under.hasFocus, isFalse);
    expect(FocusManager.instance.primaryFocus, isA<FocusScopeNode>());
  });

  group('a dialog', () {
    Widget opener(WidgetBuilder dialog) => _app(
      Builder(
        builder: (context) => Button(
          focusNode: FocusNode(debugLabel: 'opener'),
          onPressed: () =>
              $showModal<void>(context, (context, close) => dialog(context)),
          child: const Text('Open'),
        ),
      ),
    );

    Widget form(BuildContext context) => ContentDialog(
      title: const Text('Dialog'),
      content: const TextBox(),
      actions: [
        Button(
          focusNode: FocusNode(),
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Close'),
        ),
      ],
    );

    testWidgets('focuses its first control and gives the focus back', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(opener(form));
      await tester.pump();
      expect(_focused(tester, 'Open'), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      final focus = FocusManager.instance.primaryFocus!;
      expect(isTextFieldFocus(focus), isTrue);
      expect(tester.testTextInput.hasAnyClients, isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(_focused(tester, 'Close'), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.text('Dialog'), findsNothing);
      expect(_focused(tester, 'Open'), isTrue);
    });

    testWidgets('whose only control is disabled focuses it once it can be '
        'used', (tester) async {
      debugIsTvOS = true;
      // The same control throughout, as a button that waits for an answer.
      final ok = FocusNode(debugLabel: 'ok');
      addTearDown(ok.dispose);
      final ready = ValueNotifier(false);
      addTearDown(ready.dispose);
      await tester.pumpWidget(
        opener(
          (context) => ContentDialog(
            title: const Text('Dialog'),
            actions: [
              ValueListenableBuilder<bool>(
                valueListenable: ready,
                builder: (context, ready, _) => Button(
                  focusNode: ok,
                  onPressed: ready ? () => Navigator.of(context).pop() : null,
                  child: const Text('OK'),
                ),
              ),
            ],
          ),
        ),
      );
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.text('Dialog'), findsOneWidget);
      expect(ok.hasPrimaryFocus, isFalse);
      // The page under the dialog is not what the focus falls back on.
      expect(_focused(tester, 'Open'), isFalse);
      final searched = DirectionalInputScope.debugFocusSearches;
      for (var frame = 0; frame < 10; frame++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      expect(DirectionalInputScope.debugFocusSearches, searched);

      ready.value = true;
      await tester.pumpAndSettle();
      expect(ok.hasPrimaryFocus, isTrue);
    });

    testWidgets('focuses nothing by itself without a remote', (tester) async {
      await tester.pumpWidget(opener(form));
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      expect(find.text('Dialog'), findsOneWidget);
      expect(FocusManager.instance.primaryFocus, isA<FocusScopeNode>());
    });

    testWidgets('that confirms starts on the answer that changes nothing', (
      tester,
    ) async {
      debugIsTvOS = true;
      bool? answer;
      await tester.pumpWidget(
        _app(
          Builder(
            builder: (context) => Button(
              onPressed: () async => answer = await showConfirmDialog(
                context: context,
                title: 'Remove',
                subtitle: 'Remove it?',
                yesLabel: 'Yes',
                noLabel: 'No',
              ),
              child: const Text('Open'),
            ),
          ),
        ),
      );
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.text('Remove it?'), findsOneWidget);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(answer, isFalse);
    });
  });

  testWidgets('a page under a dialog cannot take the focus from it', (
    tester,
  ) async {
    debugIsTvOS = true;
    final retry = FocusNode(debugLabel: 'retry');
    addTearDown(retry.dispose);
    await tester.pumpWidget(
      _app(
        // The page has its own navigator, and the dialog is shown over it by
        // the navigator of the app.
        Navigator(
          onGenerateRoute: (settings) => PageRouteBuilder<void>(
            pageBuilder: (context, _, _) => Center(
              child: Button(
                focusNode: retry,
                onPressed: () {},
                child: const Text('Retry'),
              ),
            ),
          ),
        ),
      ),
    );
    await tester.pump();
    expect(retry.hasPrimaryFocus, isTrue);

    $showModal<void>(
      tester.element(find.text('Retry')),
      (context, close) => ContentDialog(
        title: const Text('Unavailable'),
        actions: [
          Button(
            focusNode: FocusNode(),
            onPressed: () => close(null),
            child: const Text('Close'),
          ),
        ],
      ),
    );
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Close'), isTrue);

    retry.requestFocus();
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Close'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(find.text('Unavailable'), findsNothing);
    expect(retry.hasPrimaryFocus, isTrue);
  });

  testWidgets('the focus leaves a page for the controls beside it, and not a '
      'dialog', (tester) async {
    debugIsTvOS = true;
    final track = FocusNode(debugLabel: 'track');
    final play = FocusNode(debugLabel: 'play');
    addTearDown(track.dispose);
    addTearDown(play.dispose);
    await tester.pumpWidget(
      _app(
        Column(
          children: [
            // The page has its own navigator, so its controls are in a scope
            // the playback controls are not part of.
            Expanded(
              child: DirectionalRegion(
                region: ShellRegion.content,
                child: Navigator(
                  onGenerateRoute: (settings) => PageRouteBuilder<void>(
                    pageBuilder: (context, _, _) => Center(
                      child: Button(
                        focusNode: track,
                        onPressed: () {},
                        child: const Text('Track'),
                      ),
                    ),
                  ),
                ),
              ),
            ),
            DirectionalRegion(
              region: ShellRegion.playback,
              child: Button(
                focusNode: play,
                onPressed: () {},
                child: const Text('Play'),
              ),
            ),
          ],
        ),
      ),
    );
    await tester.pump();
    track.requestFocus();
    await tester.pump();

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    expect(play.hasPrimaryFocus, isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.pump();
    expect(track.hasPrimaryFocus, isTrue);

    $showModal<void>(
      tester.element(find.text('Track')),
      (context, close) => ContentDialog(
        title: const Text('Unavailable'),
        actions: [
          Button(
            focusNode: FocusNode(),
            onPressed: () => close(null),
            child: const Text('Close'),
          ),
        ],
      ),
    );
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Close'), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pumpAndSettle();
    expect(_focused(tester, 'Close'), isTrue);
  });

  group('a menu', () {
    late RouterAwareFlyoutController controller;

    setUp(() => controller = RouterAwareFlyoutController());
    tearDown(() => controller.dispose());

    Widget menuButton() => _app(
      FlyoutTarget(
        controller: controller.controller,
        child: Button(
          focusNode: FocusNode(debugLabel: 'menu button'),
          onPressed: () => controller.showFlyout<void>(
            builder: (context) => MenuFlyout(
              items: [
                MenuFlyoutItem(text: const Text('First'), onPressed: () {}),
                DirectionalMenuFlyoutSubItem(
                  text: const Text('More'),
                  items: (context) => [
                    MenuFlyoutItem(
                      text: const Text('Inner first'),
                      onPressed: () {},
                    ),
                    MenuFlyoutItem(
                      text: const Text('Inner second'),
                      onPressed: () {},
                    ),
                  ],
                ),
              ],
            ),
          ),
          child: const Text('Menu'),
        ),
      ),
    );

    bool itemFocused(WidgetTester tester, String label) {
      final focus = FocusManager.instance.primaryFocus?.context;
      if (focus == null) return false;
      return find
          .descendant(
            of: find.byWidget(focus.widget),
            matching: find.text(label),
          )
          .evaluate()
          .isNotEmpty;
    }

    testWidgets('focuses its first item, and so does its sub-menu', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(menuButton());
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(itemFocused(tester, 'First'), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(itemFocused(tester, 'More'), isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(itemFocused(tester, 'Inner first'), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(itemFocused(tester, 'Inner second'), isTrue);
    });

    testWidgets('leaves the focus of its sub-menu to the user once a key is '
        'pressed', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(menuButton());
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      // The sub-menu builds its items twice as it opens.
      await tester.pump();
      await tester.pump();
      expect(itemFocused(tester, 'Inner first'), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(itemFocused(tester, 'Inner second'), isTrue);
      await tester.pumpAndSettle();
      expect(itemFocused(tester, 'Inner second'), isTrue);
    });

    testWidgets('gives the focus back when it closes', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(menuButton());
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(itemFocused(tester, 'First'), isTrue);

      Navigator.of(tester.element(find.text('First'))).pop();
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Menu'), isTrue);
    });
  });
}
