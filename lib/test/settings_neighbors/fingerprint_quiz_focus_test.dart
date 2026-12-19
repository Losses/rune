import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../l10n/app_localizations.dart';
import '../../screens/settings_neighbors/widgets/fingerprint_quiz_dialog.dart';
import '../../utils/platform.dart';
import '../../widgets/fingerprint/fingerprint_figure.dart';
import '../../widgets/directional_input/directional_input_scope.dart';
import '../../widgets/no_shortcuts.dart';

const _fingerprint = 'A1B2C3D4E5F60718293A4B5C6D7E8F90';

void main() {
  tearDown(() => debugIsTvOS = null);

  Future<Completer<String>> openQuiz(WidgetTester tester) async {
    tester.view.physicalSize = const Size(800, 900);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);
    final fingerprint = Completer<String>();
    await tester.pumpWidget(
      FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        builder: (context, child) => DirectionalInputScope(child: child!),
        home: FingerprintQuizDialog(
          host: '192.168.1.42:7863',
          $close: (_) {},
          loadFingerprint: (_) => fingerprint.future,
        ),
      ),
    );
    await tester.pump();
    return fingerprint;
  }

  bool cancelFocused(WidgetTester tester) =>
      Focus.of(tester.element(find.text('Cancel'))).hasPrimaryFocus;

  // The cell of the figure that the quiz asks for is a button of the same
  // kind as the options.
  List<bool> optionsFocused(WidgetTester tester) => find
      .byType(FilledButton)
      .evaluate()
      .where(
        (option) =>
            option.findAncestorWidgetOfExactType<FingerprintFigure>() == null,
      )
      .map(
        (option) =>
            FocusManager.instance.primaryFocus!.context!
                .findAncestorWidgetOfExactType<FilledButton>() ==
            option.widget,
      )
      .toList();

  testWidgets('with a remote, the options that arrive take the focus from '
      'Cancel, on the first of them', (tester) async {
    debugIsTvOS = true;
    final fingerprint = await openQuiz(tester);
    expect(cancelFocused(tester), isTrue);

    fingerprint.complete(_fingerprint);
    await tester.pumpAndSettle();
    expect(optionsFocused(tester), [true, false, false, false]);
  });

  testWidgets('with a remote, the options leave the focus alone once a key '
      'was pressed', (tester) async {
    debugIsTvOS = true;
    final fingerprint = await openQuiz(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await tester.pump();

    fingerprint.complete(_fingerprint);
    await tester.pumpAndSettle();
    expect(cancelFocused(tester), isTrue);
    expect(optionsFocused(tester), [false, false, false, false]);
  });

  testWidgets('without a remote, the options take no focus', (tester) async {
    final fingerprint = await openQuiz(tester);
    fingerprint.complete(_fingerprint);
    await tester.pumpAndSettle();
    expect(optionsFocused(tester), [false, false, false, false]);
  });

  // What tells whether a key was pressed in the dialog.
  final keyWatch = find.descendant(
    of: find.byType(FingerprintQuizDialog),
    matching: find.ancestor(
      of: find.byType(NoShortcuts),
      matching: find.byType(Focus),
    ),
  );

  testWidgets('with a remote, the dialog watches its keys', (tester) async {
    debugIsTvOS = true;
    await openQuiz(tester);
    expect(keyWatch, findsOneWidget);
  });

  testWidgets('without a remote, the dialog is not wrapped to watch its '
      'keys', (tester) async {
    await openQuiz(tester);
    expect(keyWatch, findsNothing);
  });
}
