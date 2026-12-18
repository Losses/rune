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

/// Stable hues shared by the overview, the entity drawer and the map.
Color historyWorldColor(BuildContext context, String sectorId) {
  const palette = [
    Color(0xffc4920a),
    Color(0xff4a62d8),
    Color(0xff0fa3b1),
    Color(0xffe0662a),
    Color(0xffb04c9e),
    Color(0xff6aa22a),
  ];
  final index = _sectorIndex(sectorId);
  return index == null ? FluentTheme.of(context).accentColor : palette[index];
}

