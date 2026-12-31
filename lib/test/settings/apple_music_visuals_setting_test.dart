import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/screens/settings_theme/widgets/apple_music_visuals_setting.dart';
import 'package:rune/utils/api/set_apple_music_visuals.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/widgets/settings/settings_action_block.dart';
import 'package:rune/widgets/settings/settings_box_toggle.dart';

Widget _app(void Function(bool) apply) {
  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  return MultiProvider(
    providers: [
      ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
      ChangeNotifierProvider<ResponsiveProvider>(
        create: (_) => ResponsiveProvider(sizes, () async => null),
      ),
    ],
    child: FluentApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: ScaffoldPage(content: AppleMusicVisualsSetting(apply: apply)),
    ),
  );
}

/// The settings answer outside the test's own clock, one call after another.
Future<void> _settle(WidgetTester tester) async {
  for (var call = 0; call < 3; call++) {
    await tester.runAsync(() => Future<void>.delayed(Duration.zero));
    await tester.pump();
  }
}

Future<void> _show(
  WidgetTester tester, {
  required bool enabled,
  bool available = true,
  AppleMusicVisualsState? state,
  void Function(bool)? apply,
}) async {
  await tester.runAsync(
    () => SettingsManager().setValue(kAppleMusicVisualsKey, enabled),
  );
  if (state != null) {
    AppleMusicVisualsChanged.latestRustSignal = RustSignalPack(
      AppleMusicVisualsChanged(available: available, state: state),
      Uint8List(0),
    );
    addTearDown(() => AppleMusicVisualsChanged.latestRustSignal = null);
  }
  await tester.pumpWidget(_app(apply ?? (_) {}));
  await _settle(tester);
  // Lets the screen size provider save the window size it read.
  await tester.pump(const Duration(seconds: 2));
}

void main() {
  setUpAll(() async {
    SettingsManager.useInMemoryForTesting();
    await SettingsManager().getValue<bool>(kAppleMusicVisualsKey);
  });

  final toggle = find.byType(SettingsBoxToggle);
  String subtitle(WidgetTester tester) =>
      tester.widget<SettingsBoxToggle>(toggle).subtitle;

  testWidgets('the setting is left out until it has a use', (tester) async {
    await _show(tester, enabled: false);
    expect(toggle, findsNothing);
    await tester.pumpWidget(const SizedBox());
    await _show(
      tester,
      enabled: false,
      available: false,
      state: AppleMusicVisualsState.off,
    );
    expect(toggle, findsNothing);
  });

  testWidgets('it is off at first and says that no audio is saved', (
    tester,
  ) async {
    await _show(tester, enabled: false, state: AppleMusicVisualsState.off);
    expect(tester.widget<SettingsBoxToggle>(toggle).value, isFalse);
    expect(subtitle(tester), contains("Rune doesn't save the audio"));
  });

  testWidgets('it can be turned off while Apple Music cannot play', (
    tester,
  ) async {
    await _show(
      tester,
      enabled: true,
      available: false,
      state: AppleMusicVisualsState.waiting,
    );
    expect(tester.widget<SettingsBoxToggle>(toggle).value, isTrue);
  });

  testWidgets('turning it on reaches Rust and is saved', (tester) async {
    final applied = <bool>[];
    await _show(
      tester,
      enabled: false,
      state: AppleMusicVisualsState.off,
      apply: applied.add,
    );
    tester.widget<SettingsBoxToggle>(toggle).onChanged!(true);
    await _settle(tester);
    expect(tester.widget<SettingsBoxToggle>(toggle).value, isTrue);
    expect(applied, [true]);
    final saved = await tester.runAsync(
      () => SettingsManager().getValue<bool>(kAppleMusicVisualsKey),
    );
    expect(saved, isTrue);
  });

  testWidgets('off and on again at once reach Rust as two choices', (
    tester,
  ) async {
    final applied = <bool>[];
    await _show(
      tester,
      enabled: true,
      state: AppleMusicVisualsState.noSound,
      apply: applied.add,
    );
    final onChanged = tester.widget<SettingsBoxToggle>(toggle).onChanged!;
    onChanged(false);
    onChanged(true);
    await _settle(tester);
    expect(applied, [false, true]);
    expect(tester.widget<SettingsBoxToggle>(toggle).value, isTrue);
  });

  testWidgets('it follows what Rust reports', (tester) async {
    await _show(tester, enabled: true, state: AppleMusicVisualsState.waiting);
    assignRustSignal['AppleMusicVisualsChanged']!(
      const AppleMusicVisualsChanged(
        available: true,
        state: AppleMusicVisualsState.failed,
      ).bincodeSerialize(),
      Uint8List(0),
    );
    await _settle(tester);
    expect(subtitle(tester), contains('log'));
  });

  testWidgets('silence leads to the permission', (tester) async {
    await _show(tester, enabled: true, state: AppleMusicVisualsState.noSound);
    expect(find.text('Open System Settings'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  for (final (state, text) in [
    (AppleMusicVisualsState.playsElsewhere, 'another device'),
    (AppleMusicVisualsState.anotherAppPlays, 'Another app'),
    (AppleMusicVisualsState.failed, 'log'),
  ]) {
    testWidgets('$state is explained while the setting is on', (tester) async {
      await _show(tester, enabled: true, state: state);
      expect(subtitle(tester), contains(text));
      expect(find.byType(SettingsActionBlock), findsNothing);
      await tester.pumpWidget(const SizedBox());
      await _show(tester, enabled: false, state: state);
      expect(subtitle(tester), isNot(contains(text)));
    });
  }

  test(
    'macOS asks for the permission only when the user turns it on',
    () async {
      final sent = <(bool, bool)>[];
      void send(SetAppleMusicVisuals message) =>
          sent.add((message.enabled, message.askPermission));
      setAppleMusicVisuals(true, send: send);
      setAppleMusicVisuals(false, send: send);
      for (final saved in [true, false]) {
        await SettingsManager().setValue(kAppleMusicVisualsKey, saved);
        await applySavedAppleMusicVisuals(send: send);
      }
      expect(sent, [
        (true, true),
        (false, false),
        (true, false),
        (false, false),
      ]);
    },
  );
}
