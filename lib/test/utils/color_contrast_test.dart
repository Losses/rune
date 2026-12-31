import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_color_utilities/material_color_utilities.dart';
import 'package:rune/utils/color_contrast.dart';
import 'package:rune/widgets/start_screen/utils/get_tile_colors.dart';

void main() {
  setUp(clearContrastCache);

  group('contrastColorFor', () {
    test('returns light foreground on dark backgrounds', () {
      expect(contrastColorFor(const Color(0xFF000000)), Colors.white);
      expect(contrastColorFor(const Color(0xFF1A237E)), Colors.white);
      expect(contrastColorFor(const Color(0xFF2E3440)), Colors.white);
    });

    test('returns dark foreground on light pastel backgrounds', () {
      // Material You light pastel lavender.
      expect(contrastColorFor(const Color(0xFFB5A0E8)), Colors.black);
      expect(contrastColorFor(const Color(0xFFFFFFFF)), Colors.black);
      expect(contrastColorFor(const Color(0xFFF3E5F5)), Colors.black);
      expect(contrastColorFor(const Color(0xFFFFD54F)), Colors.black);
    });

    test('selects the higher-contrast color around mid-tone boundary', () {
      for (final tone in [40.0, 48.0, 49.0, 50.0, 51.0, 52.0, 60.0]) {
        final bg = Color(Hct.from(260, 24, tone).toInt());
        final bgTone = ColorUtils.lstarFromArgb(bg.toARGB32());
        final lightRatio = Contrast.ratioOfTones(bgTone, 100.0);
        final darkRatio = Contrast.ratioOfTones(bgTone, 0.0);
        final expected = darkRatio > lightRatio ? Colors.black : Colors.white;
        expect(contrastColorFor(bg), expected, reason: 'tone=$tone');
      }
    });

    test('treats non-opaque backgrounds as opaque RGB channels', () {
      final translucentLavender = const Color(0x80B5A0E8);
      expect(contrastColorFor(translucentLavender), Colors.black);
    });

    test('supports custom light and dark foreground colors', () {
      const customLight = Color(0xFFFAFAFA);
      const customDark = Color(0xFF121212);
      expect(
        contrastColorFor(
          const Color(0xFF101010),
          light: customLight,
          dark: customDark,
        ),
        customLight,
      );
      expect(
        contrastColorFor(
          const Color(0xFFEAEAEA),
          light: customLight,
          dark: customDark,
        ),
        customDark,
      );
    });

    test('caches repeated lookups and enforces bounded LRU size', () {
      expect(contrastCacheSize, 0);

      for (int i = 0; i < maxContrastCacheEntries; i++) {
        contrastColorFor(Color(0xFF000000 | i));
      }
      expect(contrastCacheSize, maxContrastCacheEntries);

      // Repeated hit must not grow cache.
      contrastColorFor(const Color(0xFF000000));
      expect(contrastCacheSize, maxContrastCacheEntries);

      // Adding a new entry evicts the least-recently-used entry.
      contrastColorFor(const Color(0xFF123456));
      expect(contrastCacheSize, maxContrastCacheEntries);
    });
  });

  group('contrastColorForGroup', () {
    test('returns light color for empty iterable', () {
      expect(contrastColorForGroup(const []), Colors.white);
      const customLight = Color(0xFFFAFAFA);
      expect(
        contrastColorForGroup(const [], light: customLight),
        customLight,
      );
    });

    test('returns white for all-dark palettes', () {
      expect(
        contrastColorForGroup(const [
          Color(0xFF000000),
          Color(0xFF1A237E),
          Color(0xFF2E3440),
        ]),
        Colors.white,
      );
    });

    test('returns black for all-light palettes', () {
      expect(
        contrastColorForGroup(const [
          Color(0xFFFFFFFF),
          Color(0xFFF3E5F5),
          Color(0xFFFFD54F),
        ]),
        Colors.black,
      );
    });

    test('resolves uniform minimax foreground for boundary-straddling palettes',
        () {
      clearTilePaletteCache();

      final kohbaiTheme = FluentThemeData(
        accentColor: const Color(0xFFE16B8C).toAccentColor(),
      );
      final kohbaiColors = getTileColors(kohbaiTheme);
      expect(contrastColorForGroup(kohbaiColors), Colors.white);
      expect(getTileForegroundColor(kohbaiTheme), Colors.white);

      final momoTheme = FluentThemeData(
        accentColor: const Color(0xFFF596AA).toAccentColor(),
      );
      final momoColors = getTileColors(momoTheme);
      expect(contrastColorForGroup(momoColors), Colors.black);
      expect(getTileForegroundColor(momoTheme), Colors.black);

      final usuTheme = FluentThemeData(
        accentColor: const Color(0xFFB28FCE).toAccentColor(),
      );
      final usuColors = getTileColors(usuTheme);
      expect(contrastColorForGroup(usuColors), Colors.white);
      expect(getTileForegroundColor(usuTheme), Colors.white);
    });

    test('treats non-opaque backgrounds as opaque RGB channels', () {
      expect(
        contrastColorForGroup(const [
          Color(0x80B5A0E8),
          Color(0x80F3E5F5),
        ]),
        Colors.black,
      );
    });

    test('supports custom light and dark foreground colors', () {
      const customLight = Color(0xFFFAFAFA);
      const customDark = Color(0xFF121212);
      expect(
        contrastColorForGroup(
          const [Color(0xFF101010), Color(0xFF202020)],
          light: customLight,
          dark: customDark,
        ),
        customLight,
      );
      expect(
        contrastColorForGroup(
          const [Color(0xFFEAEAEA), Color(0xFFDADADA)],
          light: customLight,
          dark: customDark,
        ),
        customDark,
      );
    });
  });
}
