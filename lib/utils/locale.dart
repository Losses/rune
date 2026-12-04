import 'package:flutter/widgets.dart';

const _traditionalChinese = Locale.fromSubtags(
  languageCode: 'zh',
  scriptCode: 'Hant',
  countryCode: 'TW',
);

// Rune stores Esperanto under a regional English locale and bundles the
// Chinese language variants under the Traditional Chinese script.
const _languageAliases = {
  'eo': Locale('en', 'EO'),
  'yue': Locale.fromSubtags(
    languageCode: 'zh',
    scriptCode: 'Hant',
    countryCode: 'YUE',
  ),
  'nan': Locale.fromSubtags(
    languageCode: 'zh',
    scriptCode: 'Hant',
    countryCode: 'NAN',
  ),
  'lzh': Locale.fromSubtags(
    languageCode: 'zh',
    scriptCode: 'Hant',
    countryCode: 'LZH',
  ),
};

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

/// Resolves the system's [preferredLocales] against [supportedLocales],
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

  // Flutter breaks script-only ties by list order. Prefer the standard
  // Traditional Chinese bundle over the dialect bundles for such matches.
  final orderedSupported = <Locale>{
    defaultLocale,
    if (supportedLocales.contains(_traditionalChinese)) _traditionalChinese,
    ...supportedLocales,
  };
  final normalized = [
    for (final locale in preferredLocales)
      _normalizePreferredLocale(locale, orderedSupported),
  ];
  return basicLocaleListResolution(normalized, orderedSupported);
}

/// Keeps an explicit [locale] when supported and resolves older variants
/// through the normal fallback. Null indicates that the app follows the system.
Locale? resolveAppLocaleOverride(
  Locale? locale,
  Iterable<Locale> supportedLocales,
) {
  if (locale == null || supportedLocales.contains(locale)) return locale;
  return resolveAppLocale([locale], supportedLocales);
}

Locale _normalizePreferredLocale(Locale locale, Set<Locale> supportedLocales) {
  // Use the bundled alias when the system's language tag has no exact match.
  final language = locale.languageCode;
  final alias = _languageAliases[language];
  if (alias != null &&
      !supportedLocales.contains(locale) &&
      supportedLocales.contains(alias)) {
    return alias;
  }
  if (language != 'zh' && language != 'cmn') return locale;

  // Some platforms omit the script. Use the region to infer it while
  // preserving scripts that were supplied explicitly.
  final script =
      locale.scriptCode ??
      switch (locale.countryCode) {
        null || 'CN' || 'SG' || 'MY' => 'Hans',
        'HK' || 'MO' || 'TW' => 'Hant',
        _ => null,
      };
  return Locale.fromSubtags(
    languageCode: 'zh',
    scriptCode: script,
    countryCode: locale.countryCode,
  );
}
