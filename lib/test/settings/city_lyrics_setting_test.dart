import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../constants/configurations.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/visualizer_scenes.dart';
import '../../screens/settings_theme/widgets/city_lyrics_setting.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/settings/settings_box_combo_box.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(() async {
    SettingsManager.useInMemoryForTesting();
    // Loaded here, as it would never be in the clock of a widget test.
    await SettingsManager().getValue<String>(kVisualizerCityLyricsKey);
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
          child: _app(const ScaffoldPage(content: CityLyricsSetting())),
        ),
      );

  final box = find.byType(SettingsBoxComboBox<CityLyrics>);

  testWidgets('follows the user', (tester) async {
    final scenes = VisualizerScenesProvider.forTest(scenes: const []);
    addTearDown(scenes.dispose);
    await show(tester, scenes);
    SettingsBoxComboBox<CityLyrics> shown() => tester.widget(box);
    expect(shown().value, CityLyrics.standing);
    expect(shown().items.map((item) => item.value), CityLyrics.values);

    shown().onChanged!(CityLyrics.projected);
    await tester.pump();
    expect(shown().value, CityLyrics.projected);
    expect(scenes.cityLyrics, CityLyrics.projected);
    await tester.pump(const Duration(seconds: 2));
  });

  test('is saved, and read back at the next launch', () async {
    final scenes = VisualizerScenesProvider.forTest(scenes: const []);
    scenes.setCityLyrics(CityLyrics.projected);
    scenes.dispose();
    expect(
      await SettingsManager().getValue<String>(kVisualizerCityLyricsKey),
      'projected',
    );
    final next = VisualizerScenesProvider();
    await pumpEventQueue();
    expect(next.cityLyrics, CityLyrics.projected);
    next.dispose();
  });

  test('is standing at first, and for a value it does not know', () async {
    final settings = SettingsManager();
    await settings.removeValue<String>(kVisualizerCityLyricsKey);
    for (final unknown in [false, true]) {
      if (unknown) await settings.setValue(kVisualizerCityLyricsKey, 'new');
      final scenes = VisualizerScenesProvider();
      await pumpEventQueue();
      expect(scenes.cityLyrics, CityLyrics.standing);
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
    expect(box, findsNothing);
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
