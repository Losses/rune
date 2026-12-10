import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../widgets/select_input_section.dart';

import '../../../../utils/l10n.dart';

const String recommendationHeaderStationsValue = '__header_semantic_stations__';
const String recommendationHeaderLegacyValue = '__header_legacy_acoustic__';

List<SelectItem> recommendSelectItems(BuildContext context) {
  final s = S.of(context);
  return [
    SelectItem(
      value: '',
      title: s.noRecommendation,
      icon: Symbols.circles_ext,
    ),
    SelectItem.header(
      value: recommendationHeaderStationsValue,
      title: s.semanticStations,
    ),
    SelectItem(
      value: 'station:morning',
      title: s.stationMorning,
      icon: Symbols.wb_sunny,
    ),
    SelectItem(
      value: 'station:daytime',
      title: s.stationDaytime,
      icon: Symbols.light_mode,
    ),
    SelectItem(
      value: 'station:evening',
      title: s.stationEvening,
      icon: Symbols.wb_twilight,
    ),
    SelectItem(
      value: 'station:night',
      title: s.stationNight,
      icon: Symbols.nights_stay,
    ),
    SelectItem(
      value: 'station:midnight',
      title: s.stationMidnight,
      icon: Symbols.bedtime,
    ),
    SelectItem(
      value: 'station:energetic',
      title: s.stationEnergetic,
      icon: Symbols.bolt,
    ),
    SelectItem(
      value: 'station:relax',
      title: s.stationRelax,
      icon: Symbols.spa,
    ),
    SelectItem(
      value: 'station:upbeat',
      title: s.stationUpbeat,
      icon: Symbols.sentiment_satisfied,
    ),
    SelectItem(
      value: 'station:mellow',
      title: s.stationMellow,
      icon: Symbols.water_drop,
    ),
    SelectItem(
      value: 'station:lounge',
      title: s.stationLounge,
      icon: Symbols.weekend,
    ),
    SelectItem(
      value: 'station:emotional',
      title: s.stationEmotional,
      icon: Symbols.favorite,
    ),
    SelectItem(
      value: 'station:dance',
      title: s.stationDance,
      icon: Symbols.nightlife,
    ),
    SelectItem(
      value: 'station:extreme',
      title: s.stationExtreme,
      icon: Symbols.whatshot,
    ),
    SelectItem.header(
      value: recommendationHeaderLegacyValue,
      title: s.legacyAcoustic,
    ),
    SelectItem(
      value: 'recommend:-1',
      title: s.basedOnAll,
      icon: Symbols.blur_circular,
    ),
    SelectItem(value: 'recommend:0', title: s.group1, icon: Symbols.counter_1),
    SelectItem(value: 'recommend:1', title: s.group2, icon: Symbols.counter_2),
    SelectItem(value: 'recommend:2', title: s.group3, icon: Symbols.counter_3),
    SelectItem(value: 'recommend:3', title: s.group4, icon: Symbols.counter_4),
    SelectItem(value: 'recommend:4', title: s.group5, icon: Symbols.counter_5),
    SelectItem(value: 'recommend:5', title: s.group6, icon: Symbols.counter_6),
    SelectItem(value: 'recommend:6', title: s.group7, icon: Symbols.counter_7),
    SelectItem(value: 'recommend:7', title: s.group8, icon: Symbols.counter_8),
    SelectItem(value: 'recommend:8', title: s.group9, icon: Symbols.counter_9),
  ];
}
