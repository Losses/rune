import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/constants/settings_manager.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/screens/settings_assistant/widgets/assistant_announce_setting.dart';
import 'package:rune/screens/settings_assistant/widgets/assistant_character_setting.dart';
import 'package:rune/screens/settings_assistant/widgets/assistant_enable_setting.dart';
import 'package:rune/screens/settings_assistant/widgets/assistant_skin_setting.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/widgets/settings/settings_box_combo_box.dart';
import 'package:rune/widgets/settings/settings_box_toggle.dart';

class _Responsive extends ChangeNotifier implements ResponsiveProvider {
  @override
  bool smallerOrEqualTo(DeviceType type, [bool autoOrientation = true]) =>
      false;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Screen extends ChangeNotifier implements ScreenSizeProvider {
  @override
  Size get screenSize => const Size(1200, 800);
  @override
  Size get layoutSize => screenSize;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Widget _app() => MultiProvider(
  providers: [
    ChangeNotifierProvider<ResponsiveProvider>(create: (_) => _Responsive()),
    ChangeNotifierProvider<ScreenSizeProvider>(create: (_) => _Screen()),
  ],
  child: const FluentApp(
    localizationsDelegates: AppLocalizations.localizationsDelegates,
    supportedLocales: AppLocalizations.supportedLocales,
    home: ScaffoldPage(
      content: Column(
        children: [
          AssistantEnableSetting(),
          AssistantCharacterSetting(),
          AssistantAnnounceSetting(),
          AssistantSkinSetting(),
        ],
      ),
    ),
  ),
);

SettingsBoxToggle _toggle(WidgetTester tester, String title) =>
    tester.widget<SettingsBoxToggle>(
      find.widgetWithText(SettingsBoxToggle, title),
    );

SettingsBoxComboBox<String> _characterPicker(WidgetTester tester) =>
    tester.widget<SettingsBoxComboBox<String>>(
      find.widgetWithText(SettingsBoxComboBox<String>, 'Character'),
    );

SettingsBoxComboBox<String> _skinPicker(WidgetTester tester) =>
    tester.widget<SettingsBoxComboBox<String>>(
      find.widgetWithText(SettingsBoxComboBox<String>, 'Skin'),
    );

/// Lets the controls' async loads and writes finish, then rebuilds. The
/// settings manager's futures are created outside the test's fake async zone,
/// so their continuations only run while the real event loop turns — which
/// [WidgetTester.runAsync] allows and plain pumps do not.
Future<void> _settle(WidgetTester tester) async {
  await tester.runAsync(
    () => Future<void>.delayed(const Duration(milliseconds: 10)),
  );
  await tester.pumpAndSettle();
}

Future<T?> _stored<T>(WidgetTester tester, String key) async =>
    tester.runAsync<T?>(() => $settingsManager.getValue<T>(key));

void main() {
  setUpAll(SettingsManager.useInMemoryForTesting);

  setUp(() async {
    await $settingsManager.removeValue<bool>(kAssistantEnabledKey);
    await $settingsManager.removeValue<String>(kAssistantSkinKey);
    await $settingsManager.removeValue<bool>(kAssistantAnnounceTrackKey);
    await $settingsManager.removeValue<String>(kAssistantSheepSkinKey);
    await $settingsManager.removeValue<String>(kAssistantHandSkinKey);
  });

  group('on desktop', () {
    testWidgets('the controls default to off, Bellamy and announcements off', (
      tester,
    ) async {
      await tester.pumpWidget(_app());
      await _settle(tester);

      expect(_toggle(tester, 'Show the desktop assistant').value, isFalse);
      final picker = _characterPicker(tester);
      expect(picker.value, 'Bellamy');
      expect(picker.items.map((item) => item.value), ['Bellamy', 'Hawkin']);
      expect(_toggle(tester, 'Announce track changes').value, isFalse);
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('toggling the assistant persists the choice', (tester) async {
      await tester.pumpWidget(_app());
      await _settle(tester);

      _toggle(tester, 'Show the desktop assistant').onChanged!(false);
      await _settle(tester);
      expect(await _stored<bool>(tester, kAssistantEnabledKey), isFalse);
      expect(_toggle(tester, 'Show the desktop assistant').value, isFalse);

      _toggle(tester, 'Show the desktop assistant').onChanged!(true);
      await _settle(tester);
      expect(await _stored<bool>(tester, kAssistantEnabledKey), isTrue);
      expect(_toggle(tester, 'Show the desktop assistant').value, isTrue);
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('choosing a character persists the choice', (tester) async {
      await tester.pumpWidget(_app());
      await _settle(tester);

      _characterPicker(tester).onChanged!('Bellamy');
      await _settle(tester);
      expect(await _stored<String>(tester, kAssistantSkinKey), 'Bellamy');
      expect(_characterPicker(tester).value, 'Bellamy');
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('each character has looks of its own', (tester) async {
      await tester.pumpWidget(_app());
      await _settle(tester);
      expect(_skinPicker(tester).items.map((item) => item.value), contains('Punk'));

      _characterPicker(tester).onChanged!('Hawkin');
      await _settle(tester);
      expect(await _stored<String>(tester, kAssistantSkinKey), 'Hawkin');
      expect(_characterPicker(tester).value, 'Hawkin');
      expect(_skinPicker(tester).value, 'Classic');
      _skinPicker(tester).onChanged!('Mint');
      await _settle(tester);
      expect(await _stored<String>(tester, kAssistantHandSkinKey), 'Mint');
      expect(await _stored<String>(tester, kAssistantSheepSkinKey), isNot('Mint'));

      _characterPicker(tester).onChanged!('Bellamy');
      await _settle(tester);
      expect(_skinPicker(tester).value, 'Classic');
      _characterPicker(tester).onChanged!('Hawkin');
      // One turn for the choice of the character and one for its stored look.
      await _settle(tester);
      await _settle(tester);
      expect(_skinPicker(tester).value, 'Mint');
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('choosing a skin persists the choice', (tester) async {
      await tester.pumpWidget(_app());
      await _settle(tester);

      _skinPicker(tester).onChanged!('Punk');
      await _settle(tester);
      expect(await _stored<String>(tester, kAssistantSheepSkinKey), 'Punk');
      expect(_skinPicker(tester).value, 'Punk');
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('toggling announcements persists the choice', (tester) async {
      await tester.pumpWidget(_app());
      await _settle(tester);

      _toggle(tester, 'Announce track changes').onChanged!(true);
      await _settle(tester);
      expect(await _stored<bool>(tester, kAssistantAnnounceTrackKey), isTrue);
      expect(_toggle(tester, 'Announce track changes').value, isTrue);

      _toggle(tester, 'Announce track changes').onChanged!(false);
      await _settle(tester);
      expect(await _stored<bool>(tester, kAssistantAnnounceTrackKey), isFalse);
      expect(_toggle(tester, 'Announce track changes').value, isFalse);
    }, variant: TargetPlatformVariant.desktop());
  });

  group('with stored choices', () {
    setUp(() async {
      await $settingsManager.setValue(kAssistantEnabledKey, false);
      await $settingsManager.setValue(kAssistantSkinKey, 'Bellamy');
      await $settingsManager.setValue(kAssistantAnnounceTrackKey, true);
    });

    testWidgets('the controls read the stored choices back', (tester) async {
      await tester.pumpWidget(_app());
      await _settle(tester);

      expect(_toggle(tester, 'Show the desktop assistant').value, isFalse);
      expect(_characterPicker(tester).value, 'Bellamy');
      expect(_toggle(tester, 'Announce track changes').value, isTrue);
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('the skin picker reads the stored outfit back', (tester) async {
      await tester.runAsync(
        () => $settingsManager.setValue(kAssistantSheepSkinKey, 'Cowboy'),
      );
      await tester.pumpWidget(_app());
      await _settle(tester);

      expect(_skinPicker(tester).value, 'Cowboy');
    }, variant: TargetPlatformVariant.desktop());
  });

  group('with a retired skin stored', () {
    setUp(() async {
      await $settingsManager.setValue(kAssistantSkinKey, 'RetiredSkin');
    });

    testWidgets('the picker falls back to Bellamy', (tester) async {
      await tester.pumpWidget(_app());
      await _settle(tester);

      expect(_characterPicker(tester).value, 'Bellamy');
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('the skin picker falls back to Classic', (tester) async {
      await tester.runAsync(
        () => $settingsManager.setValue(kAssistantSheepSkinKey, 'RetiredSkin'),
      );
      await tester.pumpWidget(_app());
      await _settle(tester);

      expect(_skinPicker(tester).value, 'Classic');
    }, variant: TargetPlatformVariant.desktop());
  });

  for (final platform in [TargetPlatform.android, TargetPlatform.iOS]) {
    testWidgets('the controls render nothing on ${platform.name}', (
      tester,
    ) async {
      await tester.pumpWidget(_app());
      await tester.pumpAndSettle();

      expect(find.byType(SettingsBoxToggle), findsNothing);
      expect(find.byType(SettingsBoxComboBox<String>), findsNothing);
    }, variant: TargetPlatformVariant.only(platform));
  }
}