import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../constants/configurations.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/visualizer_scenes.dart';
import '../../screens/settings_theme/widgets/lyrics_scene_setting.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/settings/settings_box_toggle.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(() async {
    SettingsManager.useInMemoryForTesting();
    // Loaded here, as it would never be in the clock of a widget test.
    await SettingsManager().getValue<bool>(kVisualizerBehindLyricsKey);
  });

  Future<void> show(WidgetTester tester, VisualizerScenesProvider scenes) =>
      tester.pumpWidget(
        MultiProvider(
          providers: [
            ..._sizes(),
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenes,
            ),
          ],
          child: _app(const ScaffoldPage(content: LyricsSceneSetting())),
        ),
      );

  testWidgets('follows the user', (tester) async {
    final scenes = VisualizerScenesProvider.forTest(scenes: const []);
    addTearDown(scenes.dispose);
    await show(tester, scenes);
    bool? shown() =>
        tester.widget<SettingsBoxToggle>(find.byType(SettingsBoxToggle)).value;
    expect(shown(), isFalse);

    tester.widget<SettingsBoxToggle>(find.byType(SettingsBoxToggle)).onChanged!(
      true,
    );
    await tester.pump();
    expect(shown(), isTrue);
    expect(scenes.behindLyrics, isTrue);
    await tester.pump(const Duration(seconds: 2));
  });

  test('is saved', () async {
    final scenes = VisualizerScenesProvider.forTest(scenes: const []);
    addTearDown(scenes.dispose);
    for (final wanted in [true, false]) {
      scenes.setBehindLyrics(wanted);
      expect(
        await SettingsManager().getValue<bool>(kVisualizerBehindLyricsKey),
        wanted,
      );
    }
  });

  test('is off at first, and read back at the next launch', () async {
    final settings = SettingsManager();
    await settings.removeValue<bool>(kVisualizerBehindLyricsKey);
    for (final saved in [false, true]) {
      if (saved) await settings.setValue(kVisualizerBehindLyricsKey, saved);
      final scenes = VisualizerScenesProvider();
      await pumpEventQueue();
      expect(scenes.behindLyrics, saved);
      scenes.dispose();
    }
  });

  testWidgets('is left out without a GPU for the scenes', (tester) async {
    final scenes = VisualizerScenesProvider.forTest(
      scenes: const [],
      gpu: false,
    );
    addTearDown(scenes.dispose);
    await show(tester, scenes);
    expect(find.byType(SettingsBoxToggle), findsNothing);
    await tester.pump(const Duration(seconds: 2));
  });
}

Widget _app(Widget home) => FluentApp(
  theme: FluentThemeData(brightness: Brightness.light),
  localizationsDelegates: AppLocalizations.localizationsDelegates,
  supportedLocales: AppLocalizations.supportedLocales,
  locale: const Locale('en'),
  home: home,
);

List<ChangeNotifierProvider> _sizes() {
  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  return [
    ChangeNotifierProvider<ScreenSizeProvider>(create: (_) => sizes),
    ChangeNotifierProvider<ResponsiveProvider>(
      create: (_) => ResponsiveProvider(sizes, () async => null),
    ),
  ];
}
