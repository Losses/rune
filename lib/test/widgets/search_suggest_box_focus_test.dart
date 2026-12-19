import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../l10n/app_localizations.dart';
import '../../providers/responsive_providers.dart';
import '../../screens/search/widgets/search_suggest_box.dart';
import '../../utils/platform.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/directional_input/directional_focus.dart';
import '../../widgets/directional_input/directional_input_scope.dart';
import '../../widgets/rune_clickable.dart';

void main() {
  setUpAll(SettingsManager.useInMemoryForTesting);
  tearDown(() => debugIsTvOS = null);

  Future<void> pumpSearch(WidgetTester tester) async {
    final controller = TextEditingController();
    addTearDown(controller.dispose);
    await tester.pumpWidget(
      FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        builder: (context, child) => DirectionalInputScope(child: child!),
        home: ScaffoldPage(
          content: Column(
            children: [
              SearchSuggestBox(
                deviceType: DeviceType.desktop,
                controller: controller,
                searchResults: null,
                registerSearchTask: () {},
              ),
              Button(onPressed: () {}, child: const Text('Result')),
            ],
          ),
        ),
      ),
    );
    await tester.pump();
    await tester.pump();
  }

  testWidgets('with a remote, the search box takes the focus without the '
      'keyboard, and is edited after Select', (tester) async {
    debugIsTvOS = true;
    await pumpSearch(tester);
    final focus = FocusManager.instance.primaryFocus!;
    expect(isTextFieldFocus(focus), isTrue);
    expect(tester.testTextInput.hasAnyClients, isFalse);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pump();
    expect(tester.testTextInput.hasAnyClients, isTrue);
  });

  testWidgets('with a remote, the magnifier beside the box is not a stop for '
      'the focus', (tester) async {
    debugIsTvOS = true;
    await pumpSearch(tester);
    final magnifier = Focus.of(
      tester.element(
        find.descendant(
          of: find.byType(RuneClickable),
          matching: find.byType(Icon),
        ),
      ),
    );
    expect(magnifier.canRequestFocus, isFalse);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await tester.pump();
    expect(magnifier.hasFocus, isFalse);
  });

  testWidgets('without a remote, the search box is edited at once', (
    tester,
  ) async {
    await pumpSearch(tester);
    expect(tester.testTextInput.hasAnyClients, isTrue);
  });
}
