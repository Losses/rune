import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/visualizer_scenes.dart';
import '../../widgets/playback_controller/static_menu_flyout.dart';
import '../../widgets/visualizer/scene_menu.dart';

void main() {
  Future<List<String>> show(
    WidgetTester tester, {
    bool enabled = true,
    bool alwaysOffersCovers = false,
  }) async {
    final chosen = <String>[];
    await tester.pumpWidget(
      ChangeNotifierProvider<VisualizerScenesProvider>(
        create: (_) => _Scenes(),
        child: FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          locale: const Locale('en'),
          home: SceneMenu(
            enabled: enabled,
            alwaysOffersCovers: alwaysOffersCovers,
            current: () => 'builtin:Meadow',
            onChosen: chosen.add,
            child: const ColoredBox(color: Colors.black),
          ),
        ),
      ),
    );
    await tester.tapAt(const Offset(200, 200), buttons: kSecondaryButton);
    await tester.pumpAndSettle();
    return chosen;
  }

  testWidgets('has the scenes the user checked, and chooses one', (
    tester,
  ) async {
    final chosen = await show(tester);
    expect(find.text('Armillary'), findsOneWidget);
    expect(find.text('Cover wall'), findsNothing);
    await tester.tap(find.text('Meadow'));
    await tester.pumpAndSettle();
    expect(chosen, ['builtin:Meadow']);
    expect(find.byType(StaticMenuFlyout), findsNothing);
  });

  testWidgets('has the unchecked covers where they are always offered', (
    tester,
  ) async {
    await show(tester, alwaysOffersCovers: true);
    expect(find.text('Cover wall'), findsOneWidget);
  });

  testWidgets('does not open when it is off', (tester) async {
    await show(tester, enabled: false);
    expect(find.byType(StaticMenuFlyout), findsNothing);
  });
}

class _Scenes extends ChangeNotifier implements VisualizerScenesProvider {
  @override
  bool get showVisualizer => true;

  @override
  final scenes = [
    for (final path in ['builtin:Armillary', 'builtin:Meadow', 'cover'])
      VisualizerScene(
        path: path == 'cover' ? kCoverWallScenePath : path,
        name: path.split(':').last,
        group: '',
        builtin: true,
        enabled: path != 'cover',
        inputs: VisualizerSceneInputs.spectrum,
      ),
  ];

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
