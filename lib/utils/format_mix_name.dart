import 'package:fluent_ui/fluent_ui.dart';

import 'l10n.dart';
import '../l10n/app_localizations.dart';
import '../bindings/bindings.dart';

const String _kBuiltinPrefix = '\u200B';

/// Returns a localized display name for built-in semantic station mixes while
/// leaving user-created mixes and other collections untouched.
String formatCollectionDisplayName(
  BuildContext context,
  String rawName, {
  CollectionType? collectionType,
}) {
  if (collectionType != null && collectionType != CollectionType.mix) {
    return rawName;
  }
  return formatMixDisplayName(S.of(context), rawName);
}

/// Pure localization helper for built-in semantic station mix names.
///
/// Only names carrying Rune's built-in zero-width space prefix (`\u200B`) are
/// mapped, so a user-created mix literally named "Morning" keeps its exact text.
String formatMixDisplayName(AppLocalizations s, String rawName) {
  if (!rawName.startsWith(_kBuiltinPrefix)) {
    return rawName;
  }
  final key = rawName.substring(_kBuiltinPrefix.length).toLowerCase();
  return switch (key) {
    'morning' => s.stationMorning,
    'daytime' => s.stationDaytime,
    'evening' => s.stationEvening,
    'night' => s.stationNight,
    'midnight' => s.stationMidnight,
    'energetic' => s.stationEnergetic,
    'relax' => s.stationRelax,
    'upbeat' => s.stationUpbeat,
    'mellow' => s.stationMellow,
    'lounge' => s.stationLounge,
    'emotional' => s.stationEmotional,
    'dance' => s.stationDance,
    'extreme' => s.stationExtreme,
    _ => rawName,
  };
}
