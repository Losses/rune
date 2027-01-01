import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';

/// The History panorama and its flyouts use a single type ramp. The two
/// display weights are intentionally different from the navigation links.
@immutable
class HistoryMetro {
  HistoryMetro._(this._theme, this.highContrast, this._cjk);

  /// History follows the application's light and accessibility preferences.
  factory HistoryMetro.of(BuildContext context) {
    final theme = FluentTheme.of(context);
    return HistoryMetro._(
      theme,
      MediaQuery.highContrastOf(context) || MediaQuery.boldTextOf(context),
      const {
        'zh',
        'ja',
        'ko',
      }.contains(Localizations.maybeLocaleOf(context)?.languageCode),
    );
  }

  final FluentThemeData _theme;
  bool get dark => _theme.brightness == Brightness.dark;
  final bool highContrast;
  String? get _family => _theme.typography.body?.fontFamily;
  final bool _cjk;

  /// Shared decelerate curve of the panorama, map and flyout (Fast Out, Slow In).
  static const ease = Cubic(.1, .9, .2, 1);

  /// Shared accelerate curve for exiting chrome and retracting elements (Slow Out, Fast In).
  static const exit = Cubic(.9, .1, 1, .2);

  /// Win8/Metro route push duration for entering Cosmos.
  static const cosmosPushDuration = Duration(milliseconds: 367);

  /// Win8/Metro route pop duration for leaving Cosmos.
  static const cosmosPopDuration = Duration(milliseconds: 300);

  /// Post-Hero staggered UI entrance timeline (sidebar 0-300ms, identity 33-300ms, controls 66-333ms).
  static const cosmosEntranceTotalDuration = Duration(milliseconds: 333);

  /// Duration for drawing in connecting lines and canvas overlays after Hero lands.
  static const cosmosLineRevealDuration = Duration(milliseconds: 300);

  // The page itself has no fill. The app shell owns solid backgrounds and
  // native window effects. Only small marks on top of artwork or plotted
  // lines need an opaque reference color to keep text legible.
  Color get plate => _theme.micaBackgroundColor;
  Color get tile => _theme.cardColor;
  Color get accentFill => _theme.accentColor.dark;
  Color get reverseFill => _theme.accentColor.darker;
  Color get artworkCaption =>
      highContrast ? plate : plate.withValues(alpha: .88);
  Color get hairline => _theme.resources.dividerStrokeColorDefault;
  Color get ink => _theme.resources.textFillColorPrimary;
  Color get secondary {
    if (highContrast) return ink;
    final secondary = _theme.resources.textFillColorSecondary;
    // Thin captions over light acrylic need more ink than the default
    // secondary brush provides. Stay within the current theme's greys.
    return dark ? secondary : Color.lerp(secondary, ink, .5)!;
  }

  Color get muted =>
      highContrast ? ink : ink.withValues(alpha: dark ? .60 : .70);
  Color get faint =>
      highContrast ? ink : _theme.resources.textFillColorDisabled;
  Color get bar =>
      highContrast ? secondary : ink.withValues(alpha: dark ? .22 : .32);
  Color get title =>
      highContrast ? ink : ink.withValues(alpha: dark ? .50 : .54);
  Color get verticalTitle => highContrast ? ink : ink.withValues(alpha: .09);

  /// Use Rune's accent brush, moving along the same swatch if needed for
  /// small text. The native material itself cannot be sampled by Flutter.
  late final Color accent = _readableColor([
    _theme.accentColor.defaultBrushFor(_theme.brightness),
    _theme.accentColor.normal,
    dark ? _theme.accentColor.light : _theme.accentColor.darker,
    dark ? _theme.accentColor.lightest : _theme.accentColor.darkest,
  ]);

  /// Use FluentTheme's semantic caution/warning color, verifying contrast
  /// against the blended scaffold background.
  late final Color down = _readableColor([
    _theme.resources.systemFillColorCaution,
    Colors.warningPrimaryColor,
    Colors.warningSecondaryColor,
  ]);

  Color _readableColor(Iterable<Color> candidates) {
    final background = Color.alphaBlend(
      _theme.scaffoldBackgroundColor,
      plate,
    ).computeLuminance();
    final minimum = highContrast ? 7.0 : 4.5;
    for (final color in candidates) {
      final luminance = color.computeLuminance();
      if ((math.max(luminance, background) + .05) /
              (math.min(luminance, background) + .05) >=
          minimum) {
        return color;
      }
    }
    return ink;
  }

  /// Sets line height and tracking in em, like the reference stylesheet,
  /// inheriting Rune's theme font family and fallbacks.
  TextStyle type(
    double size, {
    FontWeight weight = FontWeight.w400,
    Color? color,
    double height = 1.4,
    double tracking = 0,
    bool tabular = false,
  }) {
    final baseStyle = size >= 40
        ? _theme.typography.display
        : size >= 20
        ? _theme.typography.title
        : _theme.typography.body;
    final family = baseStyle?.fontFamily ?? _family;
    final fallback =
        baseStyle?.fontFamilyFallback ??
        _theme.typography.body?.fontFamilyFallback;
    // SF Pro's optical masters are not linear in CSS weight. Calibrate the
    // thin numeric displays separately from body copy and leave increased
    // contrast or bold text to the platform.
    final apple =
        defaultTargetPlatform == TargetPlatform.iOS ||
        defaultTargetPlatform == TargetPlatform.macOS;
    // The iOS system face and fallback ideographs become hairline thin
    // at desktop display weights. iOS can still use the text optical size.
    final nativeBody = _cjk && size < 24;
    final nativeWeight =
        (!dark && size <= 18 && weight.value >= 300 && weight.value <= 400) ||
        (defaultTargetPlatform == TargetPlatform.iOS &&
            (size <= 20 || (size < 36 && weight == FontWeight.w200)));
    final axis = switch (weight) {
      FontWeight.w200 => (size * 2.2 - 40).clamp(50.0, 120.0),
      FontWeight.w300 => (size * 2 + 68).clamp(90.0, 175.0),
      FontWeight.w400 when size <= 12 => 255.0,
      FontWeight.w400 => size < 20 ? 210.0 : 300.0,
      FontWeight.w600 when size < 20 => 440.0,
      _ => weight.value.toDouble(),
    };
    final opticalSize = switch (weight) {
      FontWeight.w600 when size >= 52 => size,
      FontWeight.w200 when size < 48 => 22.75,
      FontWeight.w300 when size >= 24 && size < 32 => 22.0,
      _ => size.clamp(17.0, 24.0),
    };
    return TextStyle(
      fontFamily: family,
      fontFamilyFallback: fallback,
      fontSize: size,
      height: height,
      leadingDistribution: TextLeadingDistribution.even,
      fontWeight: apple && nativeBody && weight.value < 400
          ? FontWeight.w400
          : weight,
      fontVariations: apple && !highContrast && !nativeBody
          ? [
              if (!nativeWeight) FontVariation('wght', axis),
              FontVariation('opsz', opticalSize),
            ]
          : null,
      letterSpacing: size * tracking,
      color: color ?? ink,
      fontFeatures: tabular ? const [FontFeature.tabularFigures()] : null,
    );
  }
}
