import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_color_utilities/material_color_utilities.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/theme.dart';
import 'package:rune/utils/color_contrast.dart';
import 'package:rune/widgets/accent_icon_box.dart';
import 'package:rune/widgets/ax_reveal/widgets/reveal_effect_context.dart';
import 'package:rune/widgets/settings/settings_tile_title.dart';
import 'package:rune/widgets/start_screen/link_tile.dart';
import 'package:rune/widgets/start_screen/utils/get_tile_colors.dart';

AccentColor _swatchForTone(double hue, double chroma, double tone) {
  return AccentColor.swatch({
    'darkest': Color(Hct.from(hue, chroma, tone - 19).toInt()),
    'darker': Color(Hct.from(hue, chroma, tone - 15).toInt()),
    'dark': Color(Hct.from(hue, chroma, tone - 8).toInt()),
    'normal': Color(Hct.from(hue, chroma, tone).toInt()),
    'light': Color(Hct.from(hue, chroma, tone + 6).toInt()),
    'lighter': Color(Hct.from(hue, chroma, tone + 13).toInt()),
    'lightest': Color(Hct.from(hue, chroma, tone + 17).toInt()),
  });
}

Widget _wrapWithTheme(AppTheme appTheme, Widget child) {
  return MultiProvider(
    providers: [
      ChangeNotifierProvider<AppTheme>.value(value: appTheme),
      ChangeNotifierProvider<ScreenSizeProvider>(
        create: (_) => ScreenSizeProvider(null, false),
      ),
    ],
    child: FluentApp(
      theme: appTheme.themeData(Brightness.light),
      darkTheme: appTheme.themeData(Brightness.dark),
      themeMode: ThemeMode.dark,
      home: ScaffoldPage(
        content: RevealEffectContext(child: Center(child: child)),
      ),
    ),
  );
}

void main() {
  final lightPastelAccent = _swatchForTone(280, 32, 70);
  final darkAccent = _swatchForTone(220, 48, 35);

  group('AccentIconBox', () {
    testWidgets('uses dark icon on light pastel accentColor', (tester) async {
      final appTheme = AppTheme()..color = lightPastelAccent;
      expect(appTheme.activeColor, Colors.black);

      await tester.pumpWidget(
        _wrapWithTheme(appTheme, const AccentIconBox(icon: Symbols.devices)),
      );

      final icon = tester.widget<Icon>(find.byIcon(Symbols.devices));
      expect(icon.color, Colors.black);
    });

    testWidgets('uses light icon on dark accentColor', (tester) async {
      final appTheme = AppTheme()..color = darkAccent;
      expect(appTheme.activeColor, Colors.white);

      await tester.pumpWidget(
        _wrapWithTheme(appTheme, const AccentIconBox(icon: Symbols.devices)),
      );

      final icon = tester.widget<Icon>(find.byIcon(Symbols.devices));
      expect(icon.color, Colors.white);
    });

    testWidgets('uses contrastColorFor when backgroundColor is overridden', (
      tester,
    ) async {
      final appTheme = AppTheme()..color = darkAccent;
      await tester.pumpWidget(
        _wrapWithTheme(
          appTheme,
          const AccentIconBox(
            icon: Symbols.palette,
            backgroundColor: Color(0xFFFFEE58),
          ),
        ),
      );

      final icon = tester.widget<Icon>(find.byIcon(Symbols.palette));
      expect(icon.color, Colors.black);
    });
  });

  group('SettingsTileTitle', () {
    testWidgets('renders dark icon on light pastel accentColor', (
      tester,
    ) async {
      final appTheme = AppTheme()..color = lightPastelAccent;
      await tester.pumpWidget(
        _wrapWithTheme(
          appTheme,
          SettingsTileTitle(
            icon: Symbols.devices,
            title: 'Devices',
            subtitle: 'Manage paired devices',
            showActions: false,
            actionsBuilder: (_) => const SizedBox.shrink(),
          ),
        ),
      );

      final icon = tester.widget<Icon>(find.byIcon(Symbols.devices));
      expect(icon.color, Colors.black);
    });

    testWidgets('renders light icon on dark accentColor', (tester) async {
      final appTheme = AppTheme()..color = darkAccent;
      await tester.pumpWidget(
        _wrapWithTheme(
          appTheme,
          SettingsTileTitle(
            icon: Symbols.devices,
            title: 'Devices',
            subtitle: 'Manage paired devices',
            showActions: false,
            actionsBuilder: (_) => const SizedBox.shrink(),
          ),
        ),
      );

      final icon = tester.widget<Icon>(find.byIcon(Symbols.devices));
      expect(icon.color, Colors.white);
    });
  });

  group('LinkTile', () {
    testWidgets('matches icon and title contrast to tile background color', (
      tester,
    ) async {
      final appTheme = AppTheme()..color = lightPastelAccent;
      const testPath = '/library';
      final themeData = appTheme.themeData(Brightness.dark);
      final colors = getTileColors(themeData);
      final expectedBg = colors[testPath.hashCode % colors.length];
      final expectedFg = contrastColorFor(expectedBg);

      await tester.pumpWidget(
        _wrapWithTheme(
          appTheme,
          SizedBox(
            width: 120,
            height: 120,
            child: LinkTile(
              title: 'Library',
              path: testPath,
              icon: Symbols.library_music,
              onPressed: () {},
            ),
          ),
        ),
      );

      final icon = tester.widget<Icon>(find.byIcon(Symbols.library_music));
      final title = tester.widget<Text>(find.text('Library'));
      expect(icon.color, expectedFg);
      expect(title.style?.color, expectedFg);
    });

    testWidgets('uses light foreground on dark accent tile', (tester) async {
      final appTheme = AppTheme()..color = darkAccent;
      const testPath = '/albums';

      await tester.pumpWidget(
        _wrapWithTheme(
          appTheme,
          SizedBox(
            width: 120,
            height: 120,
            child: LinkTile(
              title: 'Albums',
              path: testPath,
              icon: Symbols.album,
              onPressed: () {},
            ),
          ),
        ),
      );

      final icon = tester.widget<Icon>(find.byIcon(Symbols.album));
      final title = tester.widget<Text>(find.text('Albums'));
      expect(icon.color, Colors.white);
      expect(title.style?.color, Colors.white);
    });
  });
}
