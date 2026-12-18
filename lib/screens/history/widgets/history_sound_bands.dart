part of 'history_charts.dart';

int? _sectorIndex(String id) => switch (id) {
  'acoustic' || 'organic' || 'world_0' || 'S02' => 0,
  'electronic' || 'synthetic' || 'world_1' || 'S03' => 1,
  'ambient' || 'atmospheric' || 'world_2' || 'S01' => 2,
  'energetic' || 'driving' || 'world_3' || 'S05' => 3,
  'melancholic' || 'intimate' || 'world_4' || 'S04' => 4,
  'eclectic' || 'experimental' || 'world_5' || 'S06' => 5,
  _ => null,
};

/// Localized names for the sectors shared with Cosmos. Preserve future IDs.
String historyWorldName(BuildContext context, String sectorId) {
  final s = S.of(context);
  return switch (_sectorIndex(sectorId)) {
    0 => s.historyWorldAcoustic.toLowerCase(),
    1 => s.historyWorldElectronic.toLowerCase(),
    2 => s.historyWorldAmbient.toLowerCase(),
    3 => s.historyWorldKinetic.toLowerCase(),
    4 => s.historyWorldIndie.toLowerCase(),
    5 => s.historyWorldOrchestral.toLowerCase(),
    _ => sectorId.isEmpty ? s.historyOther : sectorId,
  };
}

/// The biggest increase in share of mapped plays. A half point threshold
/// prevents tiny movements from being called out as a change.
({String id, double points})? historyWorldGain(
  List<HistorySoundWorldShare> current,
  Map<String, double> previous,
) {
  if (previous.isEmpty) return null;
  ({String id, double points})? best;
  for (final world in current) {
    final change = world.sharePct - (previous[world.sectorId] ?? 0);
    if (change > (best?.points ?? .5)) {
      best = (id: world.sectorId, points: change);
    }
  }
  return best;
}

enum HistoryWorldRole { filledSurface, dataMark }

/// Equal-luminance hues shared by the overview, the entity drawer and the map.
/// Derived in HCT from semantic base hues harmonized toward the theme accent.
Color historyWorldColor(
  BuildContext context,
  String sectorId, {
  HistoryWorldRole role = HistoryWorldRole.dataMark,
}) {
  const baseHues = [75.0, 265.0, 200.0, 35.0, 325.0, 135.0];
  final theme = FluentTheme.of(context);
  final dark = theme.brightness == Brightness.dark;
  final highContrast =
      MediaQuery.highContrastOf(context) || MediaQuery.boldTextOf(context);
  final accentArgb = theme.accentColor.normal.hexValue;
  final targetTone = switch (role) {
    HistoryWorldRole.filledSurface => highContrast ? 32.0 : 40.0,
    HistoryWorldRole.dataMark =>
      dark
          ? (highContrast ? 80.0 : 72.0)
          : (highContrast ? 35.0 : 42.0),
  };
  final targetChroma = highContrast ? 48.0 : 42.0;
  final index = _sectorIndex(sectorId);
  if (index == null) {
    final accentHct = Hct.fromInt(accentArgb);
    return Color(
      Hct.from(
        accentHct.hue,
        accentHct.chroma.clamp(24.0, 56.0),
        targetTone,
      ).toInt(),
    );
  }
  final harmonized = Hct.fromInt(
    Blend.harmonize(
      Hct.from(baseHues[index], targetChroma, 50.0).toInt(),
      accentArgb,
    ),
  );
  return Color(Hct.from(harmonized.hue, targetChroma, targetTone).toInt());
}

