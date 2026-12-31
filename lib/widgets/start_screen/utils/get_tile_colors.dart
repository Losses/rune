import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/color_brightness.dart';
import '../../../utils/color_contrast.dart';

typedef _TilePaletteCacheKey = (int accentHex, int darkerHex);

/// Maximum number of entries retained in the tile palette cache.
const int maxTilePaletteCacheEntries = 64;

/// Cached tile background colors paired with a uniform foreground color
/// computed via minimax contrast across the entire palette.
class TilePalette {
  final List<Color> colors;
  final Color foregroundColor;

  const TilePalette({
    required this.colors,
    required this.foregroundColor,
  });
}

final Map<_TilePaletteCacheKey, TilePalette> _tilePaletteCache =
    <_TilePaletteCacheKey, TilePalette>{};

/// Returns the cached [TilePalette] for [theme]'s accent color.
TilePalette getTilePalette(FluentThemeData theme) {
  final _TilePaletteCacheKey key = (
    theme.accentColor.hexValue,
    theme.accentColor.darker.hexValue,
  );

  final TilePalette? cached = _tilePaletteCache.remove(key);
  if (cached != null) {
    _tilePaletteCache[key] = cached;
    return cached;
  }

  final List<Color> colors = List<Color>.unmodifiable([
    theme.accentColor.darker,
    theme.accentColor.darken(0.1),
    theme.accentColor.darken(0.15),
    theme.accentColor.darken(0.2),
    theme.accentColor.darken(0.25),
  ]);

  final TilePalette palette = TilePalette(
    colors: colors,
    foregroundColor: contrastColorForGroup(colors),
  );

  if (_tilePaletteCache.length >= maxTilePaletteCacheEntries) {
    _tilePaletteCache.remove(_tilePaletteCache.keys.first);
  }
  _tilePaletteCache[key] = palette;
  return palette;
}

/// Returns the 5 tile background colors derived from [theme]'s accent color.
List<Color> getTileColors(FluentThemeData theme) =>
    getTilePalette(theme).colors;

/// Returns the uniform foreground color for tiles derived from [theme]'s
/// accent color, chosen to maximize the worst-case WCAG contrast ratio across
/// all 5 tile colors.
Color getTileForegroundColor(FluentThemeData theme) =>
    getTilePalette(theme).foregroundColor;

/// Clears the internal tile palette cache (for tests).
@visibleForTesting
void clearTilePaletteCache() => _tilePaletteCache.clear();
