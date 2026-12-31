import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_color_utilities/material_color_utilities.dart';

import 'color_brightness.dart';

typedef _ContrastCacheKey = (int background, int light, int dark);

/// Maximum number of entries retained in the contrast color cache.
const int maxContrastCacheEntries = 256;

final Map<_ContrastCacheKey, Color> _contrastCache =
    <_ContrastCacheKey, Color>{};

/// Returns whichever of [light] or [dark] achieves the higher WCAG contrast
/// ratio against [background], using `material_color_utilities` tone luminance.
///
/// Non-opaque backgrounds are evaluated by their opaque RGB channels
/// (`alpha` forced to `0xFF`). Results are stored in a bounded LRU cache of at
/// most [maxContrastCacheEntries] entries so repeated `build()` calls are O(1).
Color contrastColorFor(
  Color background, {
  Color light = Colors.white,
  Color dark = Colors.black,
}) {
  final int bgArgb = background.hexValue | 0xFF000000;
  final int lightArgb = light.hexValue | 0xFF000000;
  final int darkArgb = dark.hexValue | 0xFF000000;
  final _ContrastCacheKey key = (bgArgb, lightArgb, darkArgb);

  final Color? cached = _contrastCache.remove(key);
  if (cached != null) {
    _contrastCache[key] = cached;
    return cached;
  }

  final double bgTone = ColorUtils.lstarFromArgb(bgArgb);
  final double lightTone = ColorUtils.lstarFromArgb(lightArgb);
  final double darkTone = ColorUtils.lstarFromArgb(darkArgb);

  final double lightRatio = Contrast.ratioOfTones(bgTone, lightTone);
  final double darkRatio = Contrast.ratioOfTones(bgTone, darkTone);

  final Color resolved = darkRatio > lightRatio ? dark : light;

  if (_contrastCache.length >= maxContrastCacheEntries) {
    _contrastCache.remove(_contrastCache.keys.first);
  }
  _contrastCache[key] = resolved;
  return resolved;
}

/// Returns whichever of [light] or [dark] achieves the higher worst-case
/// (minimum) WCAG contrast ratio across all [backgrounds], using
/// `material_color_utilities` tone luminance.
///
/// Non-opaque backgrounds are evaluated by their opaque RGB channels
/// (`alpha` forced to `0xFF`). Returns [light] if [backgrounds] is empty.
Color contrastColorForGroup(
  Iterable<Color> backgrounds, {
  Color light = Colors.white,
  Color dark = Colors.black,
}) {
  final double lightTone = ColorUtils.lstarFromArgb(
    light.hexValue | 0xFF000000,
  );
  final double darkTone = ColorUtils.lstarFromArgb(
    dark.hexValue | 0xFF000000,
  );

  double minLightRatio = double.infinity;
  double minDarkRatio = double.infinity;
  bool hasBackground = false;

  for (final Color background in backgrounds) {
    hasBackground = true;
    final double bgTone = ColorUtils.lstarFromArgb(
      background.hexValue | 0xFF000000,
    );
    final double lightRatio = Contrast.ratioOfTones(bgTone, lightTone);
    final double darkRatio = Contrast.ratioOfTones(bgTone, darkTone);
    if (lightRatio < minLightRatio) {
      minLightRatio = lightRatio;
    }
    if (darkRatio < minDarkRatio) {
      minDarkRatio = darkRatio;
    }
  }

  if (!hasBackground) {
    return light;
  }

  return minDarkRatio > minLightRatio ? dark : light;
}

/// Clears the internal contrast color cache (for tests).
@visibleForTesting
void clearContrastCache() => _contrastCache.clear();

/// Returns the current number of entries in the contrast color cache (for tests).
@visibleForTesting
int get contrastCacheSize => _contrastCache.length;
