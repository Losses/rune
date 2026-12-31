import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_color_utilities/material_color_utilities.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/theme.dart';
import 'package:rune/widgets/accent_icon_box.dart';
import 'package:rune/widgets/ax_reveal/widgets/reveal_effect_context.dart';
import 'package:rune/widgets/settings/settings_tile_title.dart';
import 'package:rune/widgets/start_screen/band_link_tile.dart';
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
    List<String> keysCoveringAllBuckets(int bucketCount) {
      final Map<int, String> byBucket = {};
      int candidate = 0;
      while (byBucket.length < bucketCount) {
        final String key = '/bucket_$candidate';
        byBucket.putIfAbsent(key.hashCode % bucketCount, () => key);
        candidate++;
      }
      return List.generate(bucketCount, (index) => byBucket[index]!);
    }

    testWidgets('uses uniform group foreground color for tile palette', (
      tester,
    ) async {
      final appTheme = AppTheme()..color = lightPastelAccent;
      const testPath = '/library';
      final themeData = appTheme.themeData(Brightness.dark);
      final expectedFg = getTileForegroundColor(themeData);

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

    testWidgets(
      'renders identical foreground across all 5 KOHBAI tiles',
      (tester) async {
        final appTheme = AppTheme()
          ..color = const Color(0xFFE16B8C).toAccentColor();
        final paths = keysCoveringAllBuckets(5);
        final expectedFg =
            getTileForegroundColor(appTheme.themeData(Brightness.dark));
        expect(expectedFg, Colors.white);

        await tester.pumpWidget(
          _wrapWithTheme(
            appTheme,
            Row(
              children: [
                for (int i = 0; i < paths.length; i++)
                  SizedBox(
                    width: 80,
                    height: 80,
                    child: LinkTile(
                      title: 'Tile $i',
                      path: paths[i],
                      icon: Symbols.music_note,
                      onPressed: () {},
                    ),
                  ),
              ],
            ),
          ),
        );

        final icons =
            tester.widgetList<Icon>(find.byIcon(Symbols.music_note)).toList();
        expect(icons.length, 5);
        for (int i = 0; i < icons.length; i++) {
          expect(icons[i].color, expectedFg, reason: 'LinkTile icon $i');
          final title = tester.widget<Text>(find.text('Tile $i'));
          expect(
            title.style?.color,
            expectedFg,
            reason: 'LinkTile title $i',
          );
        }
      },
    );

    testWidgets(
      'renders identical foreground across all 5 MOMO tiles',
      (tester) async {
        final appTheme = AppTheme()
          ..color = const Color(0xFFF596AA).toAccentColor();
        final paths = keysCoveringAllBuckets(5);
        final expectedFg =
            getTileForegroundColor(appTheme.themeData(Brightness.dark));
        expect(expectedFg, Colors.black);

        await tester.pumpWidget(
          _wrapWithTheme(
            appTheme,
            Row(
              children: [
                for (int i = 0; i < paths.length; i++)
                  SizedBox(
                    width: 80,
                    height: 80,
                    child: LinkTile(
                      title: 'Momo $i',
                      path: paths[i],
                      icon: Symbols.music_note,
                      onPressed: () {},
                    ),
                  ),
              ],
            ),
          ),
        );

        final icons =
            tester.widgetList<Icon>(find.byIcon(Symbols.music_note)).toList();
        expect(icons.length, 5);
        for (int i = 0; i < icons.length; i++) {
          expect(icons[i].color, expectedFg, reason: 'LinkTile icon $i');
          final title = tester.widget<Text>(find.text('Momo $i'));
          expect(
            title.style?.color,
            expectedFg,
            reason: 'LinkTile title $i',
          );
        }
      },
    );
  });

  group('BandLinkTile', () {
    List<String> titlesCoveringAllBuckets(int bucketCount) {
      final Map<int, String> byBucket = {};
      int candidate = 0;
      while (byBucket.length < bucketCount) {
        final String key = 'Band $candidate';
        byBucket.putIfAbsent(key.hashCode % bucketCount, () => key);
        candidate++;
      }
      return List.generate(bucketCount, (index) => byBucket[index]!);
    }

    testWidgets(
      'renders identical foreground across all 5 KOHBAI band tiles',
      (tester) async {
        final appTheme = AppTheme()
          ..color = const Color(0xFFE16B8C).toAccentColor();
        final titles = titlesCoveringAllBuckets(5);
        final expectedFg =
            getTileForegroundColor(appTheme.themeData(Brightness.dark));
        expect(expectedFg, Colors.white);

        await tester.pumpWidget(
          _wrapWithTheme(
            appTheme,
            Row(
              children: [
                for (final title in titles)
                  SizedBox(
                    width: 60,
                    height: 60,
                    child: BandLinkTile(
                      title: title,
                      icon: Symbols.graphic_eq,
                      onPressed: () {},
                    ),
                  ),
              ],
            ),
          ),
        );

        final icons =
            tester.widgetList<Icon>(find.byIcon(Symbols.graphic_eq)).toList();
        expect(icons.length, 5);
        for (int i = 0; i < icons.length; i++) {
          expect(icons[i].color, expectedFg, reason: 'BandLinkTile icon $i');
        }
      },
    );

    testWidgets(
      'renders identical foreground across all 5 MOMO band tiles',
      (tester) async {
        final appTheme = AppTheme()
          ..color = const Color(0xFFF596AA).toAccentColor();
        final titles = titlesCoveringAllBuckets(5);
        final expectedFg =
            getTileForegroundColor(appTheme.themeData(Brightness.dark));
        expect(expectedFg, Colors.black);

        await tester.pumpWidget(
          _wrapWithTheme(
            appTheme,
            Row(
              children: [
                for (final title in titles)
                  SizedBox(
                    width: 60,
                    height: 60,
                    child: BandLinkTile(
                      title: title,
                      icon: Symbols.graphic_eq,
                      onPressed: () {},
                    ),
                  ),
              ],
            ),
          ),
        );

        final icons =
            tester.widgetList<Icon>(find.byIcon(Symbols.graphic_eq)).toList();
        expect(icons.length, 5);
        for (int i = 0; i < icons.length; i++) {
          expect(icons[i].color, expectedFg, reason: 'BandLinkTile icon $i');
        }
      },
    );
  });
}
