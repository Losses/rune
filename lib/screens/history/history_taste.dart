import 'package:fluent_ui/fluent_ui.dart';

import '../../bindings/bindings.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import 'details/history_detail_state.dart';
import 'details/history_detail_widgets.dart';
import 'details/history_release_shelf.dart';
import 'details/history_share_matrix.dart';
import 'details/history_volumes.dart';
import 'history_entity_flyout.dart';
import 'history_route_parameters.dart';
import 'widgets/history_charts.dart';
import 'widgets/history_metro.dart';
import 'widgets/history_raw_widgets.dart';

/// Changes in mapped listening, seasonal highlights and release-year shelf.
class HistoryTastePage extends StatefulWidget {
  const HistoryTastePage({super.key});

  @override
  State<HistoryTastePage> createState() => _HistoryTastePageState();
}

class _HistoryTastePageState
    extends HistoryDetailState<HistoryTastePage, HistoryTastePayload> {
  late HistoryWorldSeries _series;
  late List<HistoryReleaseYearBucket> _years;

  @override
  String get reportTitle => S.of(context).historySoundWorlds;

  @override
  HistoryDeepPageKind get kind => const HistoryDeepPageKindTaste();

  @override
  HistoryTastePayload unwrap(HistoryDeepPagePayload payload) =>
      (payload as HistoryDeepPagePayloadTaste).value;

  @override
  bool hasEntries(HistoryTastePayload report) =>
      report.seasons.any((season) => season.plays > 0) ||
      report.releaseYears.isNotEmpty ||
      report.soundWorlds.isNotEmpty;

  @override
  void onReportLoaded(HistoryTastePayload data) {
    _series = HistoryWorldSeries(
      data,
      currentHistoryRange(activeScope!, today),
    );
    _years = data.releaseYears.where((year) => year.plays > 0).toList()
      ..sort((a, b) => a.releaseYear.compareTo(b.releaseYear));
  }

  Widget _worlds(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final best = _series.worlds.firstOrNull;
    final gain = _series.largestGain;
    final prior = previousName(context);
    return DetailPane(
      title: reportTitle,
      width: 720,
      children: [
        if (best == null)
          Text(s.historyNoWorlds)
        else ...[
          DetailLabel(s.historyTopSoundWorld),
          DetailName(historyWorldName(context, best.sectorId)),
          DetailClaim(
            prior == null || _series.previousShares.isEmpty
                ? '${s.historyMappedPlays}, ${_series.mappedPlays}'
                : gain != null && gain.points > .5
                ? s.historyWorldIncreased(
                    historyWorldName(context, gain.id),
                    gain.points.round(),
                    prior,
                  )
                : s.historyWorldSteady,
          ),
          HistoryShareMatrix(series: _series),
        ],
        HistoryAction(
          label: s.historyTrackMap,
          onPressed: () => $push(historyCosmosRoute),
          child: Container(
            alignment: AlignmentDirectional.centerStart,
            constraints: const BoxConstraints(minHeight: 44),
            child: Text(s.historyTrackMap, style: m.type(14, color: m.accent)),
          ),
        ),
      ],
    );
  }

  Widget _seasons(BuildContext context, HistoryTastePayload report) {
    final s = S.of(context);
    return DetailPane(
      title: s.historyThroughSeasons,
      width: 440,
      children: [
        artistHighlights(
          HistoryArtistGrouping.seasons,
          (artists) => DetailGrid(
            minWidth: 166,
            maxColumns: 2,
            spacing: 20,
            children: [
              for (final (i, season) in report.seasons.indexed)
                _Season(
                  season: season,
                  lead: artists[i],
                  plays: _series.seasons[season.season] ?? const {},
                ),
            ],
          ),
        ),
      ],
    );
  }

  @override
  List<Widget> sections(BuildContext context, HistoryTastePayload report) => [
    _worlds(context),
    _seasons(context, report),
    DetailPane(
      title: S.of(context).historyReleaseYears,
      width: 440,
      children: [
        if (_years.isEmpty)
          Text(S.of(context).historyNoReleaseYears)
        else
          HistoryEntrance(
            index: 1,
            child: HistoryReleaseShelf(years: _years),
          ),
      ],
    ),
  ];
}

class _Season extends StatelessWidget {
  const _Season({
    required this.season,
    required this.plays,
    required this.lead,
  });

  final HistoryRelatedEntityItem? lead;

  final HistorySeasonSummary season;
  final Map<String, int> plays;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final name = switch (season.season) {
      'Spring' => s.historySpring,
      'Summer' => s.historySummer,
      'Autumn' => s.historyAutumn,
      'Winter' => s.historyWinter,
      _ => season.season,
    };
    final ranked = plays.entries.where((e) => e.value > 0).toList()
      ..sort((a, b) => b.value.compareTo(a.value));
    final count = ranked.fold<int>(0, (sum, e) => sum + e.value);
    final best = ranked.firstOrNull;
    String share(int plays) => detailPercent(100 * plays / count);
    final description = [
      name,
      s.historyPlaysCount(season.plays),
      historySpokenDuration(context, season.listenedMs),
      if (count > 0) '${s.historyMappedPlays}, $count',
      for (final e in ranked)
        '${historyWorldName(context, e.key)} ${share(e.value)}',
    ].join(', ');
    final summary = Semantics(
      label: description,
      container: true,
      excludeSemantics: true,
      child: Tooltip(
        message: description,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            DetailLabel(name),
            const SizedBox(height: 6),
            ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 48),
              child: Text(
                best == null ? '—' : historyWorldName(context, best.key),
                style: m.type(20, weight: FontWeight.w300, height: 1.2),
              ),
            ),
            const SizedBox(height: 5),
            ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 34),
              child: Text(
                [
                  if (best != null) share(best.value),
                  s.historyPlaysCount(season.plays),
                  if (lead != null) lead!.name,
                ].join(', '),
                style: m.type(12, color: m.muted),
              ),
            ),
            if (best != null) ...[
              const SizedBox(height: 10),
              SizedBox(
                height: 10,
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final entry in ranked)
                      Expanded(
                        flex: entry.value,
                        child: Padding(
                          padding: const EdgeInsetsDirectional.only(end: 2),
                          child: ColoredBox(
                            color: historyWorldColor(
                              context,
                              entry.key,
                              role: HistoryWorldRole.dataMark,
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ],
          ],
        ),
      ),
    );
    final artist = lead;
    if (artist == null) return summary;
    return HistoryAction(
      label: '$description, ${s.historyTopArtist}, ${artist.name}',
      onPressed: () => showHistoryEntity(
        HistoryEntityParameter(
          kind: HistoryEntityKindSignal.artist,
          key: artist.key,
          displayName: artist.name,
        ),
      ),
      child: summary,
    );
  }
}
