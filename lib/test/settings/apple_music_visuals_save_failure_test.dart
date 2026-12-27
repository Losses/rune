import 'dart:io';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path_provider_platform_interface/path_provider_platform_interface.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/screens/settings_theme/widgets/apple_music_visuals_setting.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/widgets/settings/settings_box_toggle.dart';

class _Paths extends PathProviderPlatform {
  _Paths(this.path);

  final String path;

  @override
  Future<String?> getApplicationDocumentsPath() async => path;
  @override
  Future<String?> getApplicationSupportPath() async => path;
}

void main() {
  testWidgets('turning it off reaches Rust even when it cannot be saved', (
    tester,
  ) async {
    final applied = <bool?>[];
    await tester.runAsync(() async {
      final root = await Directory.systemTemp.createTemp('rune-visuals-save');
      addTearDown(() => root.delete(recursive: true));
      final folder = await Directory('${root.path}/settings').create();
      PathProviderPlatform.instance = _Paths(folder.path);
      await SettingsManager().setValue(kAppleMusicVisualsKey, true);
      // Nothing can be written where a file stands in for the folder.
      await folder.delete(recursive: true);
      await File(folder.path).create();
    });
    AppleMusicVisualsChanged.latestRustSignal = RustSignalPack(
      const AppleMusicVisualsChanged(
        available: true,
        state: AppleMusicVisualsState.following,
      ),
      Uint8List(0),
    );
    addTearDown(() => AppleMusicVisualsChanged.latestRustSignal = null);
    final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
          ChangeNotifierProvider<ResponsiveProvider>(
            create: (_) => ResponsiveProvider(sizes, () async => null),
          ),
        ],
        child: FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: ScaffoldPage(
            content: AppleMusicVisualsSetting(
              applySaved: () async => applied.add(
                await SettingsManager().getValue<bool>(kAppleMusicVisualsKey),
              ),
            ),
          ),
        ),
      ),
    );
    await tester.pump(const Duration(seconds: 2));

    final toggle = tester.widget<SettingsBoxToggle>(
      find.byType(SettingsBoxToggle),
    );
    await tester.runAsync(
      () => expectLater(
        toggle.onChanged!(false) as Future<void>,
        throwsA(isA<FileSystemException>()),
      ),
    );
    expect(applied, [false]);
  });
}
