import 'package:flutter/widgets.dart';

/// Parses a serialized locale string (`language|s_Script|c_Country`) into a
/// [Locale].
Locale? localeFromString(String? x) {
  if (x == null) return null;

  final parts = x.split('|');
  String? languageCode;
  String? scriptCode;
  String? countryCode;

  for (var part in parts) {
    if (part.startsWith('s_')) {
      scriptCode = part.substring(2);
    } else if (part.startsWith('c_')) {
      countryCode = part.substring(2);
    } else {
      languageCode ??= part;
    }
  }

  if (languageCode != null) {
    return Locale.fromSubtags(
      languageCode: languageCode,
      scriptCode: scriptCode,
      countryCode: countryCode,
    );
  }

  return null;
}

/// Resolves the app locale from [preferredLocales] against [supportedLocales],
/// falling back to English (`en`) instead of `supportedLocales.first` (`de`)
/// when no preferred locale matches (for example under POSIX `C` or an
/// unsupported system language).
Locale resolveAppLocale(
  List<Locale>? preferredLocales,
  Iterable<Locale> supportedLocales,
) {
  final defaultLocale = supportedLocales.firstWhere(
    (locale) =>
        locale.languageCode == 'en' &&
        locale.scriptCode == null &&
        locale.countryCode == null,
    orElse: () => supportedLocales.first,
  );

  if (preferredLocales == null || preferredLocales.isEmpty) {
    return defaultLocale;
  }

  final orderedSupported = <Locale>[
    defaultLocale,
    ...supportedLocales.where((locale) => locale != defaultLocale),
  ];

  return basicLocaleListResolution(preferredLocales, orderedSupported);
}
