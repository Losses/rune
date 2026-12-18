import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart' show NumberFormat;
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../utils/l10n.dart';
import 'collection/history_rankings.dart';
import 'details/history_detail_state.dart';
import 'details/history_detail_widgets.dart';
import 'history_entity_flyout.dart';
import 'history_route_parameters.dart';
import 'widgets/history_charts.dart';
import 'widgets/history_metro.dart';
import 'widgets/history_raw_widgets.dart';

/// Interactive local-hour dial, selected-hour sound profile and dayparts.
class HistoryClockPage extends StatefulWidget {
  const HistoryClockPage({super.key});

  @override
  State<HistoryClockPage> createState() => _HistoryClockPageState();
}

class _HistoryClockPageState
    extends HistoryDetailState<HistoryClockPage, HistoryClockPayload> {
  final _hourAnchor = GlobalKey();
  int _peak = 0;
  int _hour = 0;
  bool _keepSelection = false;

  @override
  String get reportTitle => S.of(context).historyHours;

  @override
  HistoryDeepPageKind get kind {
    _keepSelection = report != null && hasEntries(report!);
    return HistoryDeepPageKindClock(
      selectedHour: _keepSelection
          ? _hour
          : context.read<HistoryScopeProvider>().selectedClockHour,
      includePeriodTone: true,
    );
  }

  @override
  HistoryClockPayload unwrap(HistoryDeepPagePayload payload) =>
      (payload as HistoryDeepPagePayloadClock).value;

  @override
  bool hasEntries(HistoryClockPayload report) =>
      report.hourlyPlays.any((n) => n > 0);

  @override
  void onReportLoaded(HistoryClockPayload data) {
    _peak = _busiest(data.hourlyPlays, 0, 23);
    if (_keepSelection) return;
    final requested = context.read<HistoryScopeProvider>().selectedClockHour;
    _hour = requested?.clamp(0, 23) ?? data.selectedHour?.hour ?? _peak;
    if (requested != null) revealHistoryDetail(_hourAnchor);
  }

  int _busiest(List<int> plays, int start, int end) {
    var best = start.clamp(0, 23);
    for (int h = best + 1; h <= end && h < 24 && h < plays.length; h++) {
      if (plays[h] > plays[best]) best = h;
    }
    return best;
  }

  void _selectHour(int hour, {bool reveal = true}) {
    if (_hour != hour) {
      setState(() => _hour = hour);
      context.read<HistoryScopeProvider>().setSelectedClockHour(hour);
    }
    if (reveal) revealHistoryDetail(_hourAnchor);
  }

  Future<HistorySelectedHourDetail> _loadHour(int hour) async {
    final result = unwrap(
      await request(
        activeScope!,
        HistoryDeepPageKindClock(selectedHour: hour, includePeriodTone: false),
      ),
    );
    final selected = result.selectedHour;
    if (selected == null || selected.hour != hour) {
      throw StateError('Missing selected clock hour');
    }
    return selected;
  }

  Widget _dial(BuildContext context, HistoryClockPayload report) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    return DetailPane(
      title: s.historyHours,
      width: 640,
      summary: HistoryFigure(
        value: formatHourLabel(_peak),
        label: s.historyPeakHour,
        size: layout.heroSize,
      ),
      children: [
        DetailClaim(
          '${s.historyPlaysCount(report.hourlyPlays[_peak])} · ${s.historyPickHour}',
        ),
        LayoutBuilder(
          builder: (context, constraints) {
            final size = math.min(
              constraints.maxWidth,
              (layout.chartHeight + 86).clamp(320.0, 620.0),
            );
            return HistoryHourDial(
              hourlyPlays: report.hourlyPlays,
              height: historyDetailStrip(context)
                  ? math.min(size, MediaQuery.sizeOf(context).height)
                  : size,
              selected: _hour,
              onSelected: _selectHour,
            );
          },
        ),
      ],
    );
  }

  Widget _profile(BuildContext context, HistorySelectedHourDetail hour) {
    final s = S.of(context);
    final profile = hour.toneProfile;
    final m = HistoryMetro.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    // Reserve the first two rows for the sound profile. The tall mobile
    // layout has a continuous scroll and can show every returned track.
    final tracks = layout.isHorizontal
        ? hour.topTracks.take(((layout.detailHeight - 470) ~/ 54).clamp(1, 4))
        : hour.topTracks;
    final analyzed = profile.analyzedPlays;
    final bpm = profile.avgBpm;
    final baseline = report?.periodTone;
    final compare = baseline != null && baseline.analyzedPlays > 0;
    final tones = [
      (s.toneMood, profile.valence, baseline?.valence),
      (s.historyArousal, profile.arousal, baseline?.arousal),
      (s.toneEnergy, profile.energy, baseline?.energy),
      (s.historyDanceability, profile.danceability, baseline?.danceability),
      (s.historyAcousticness, profile.acousticness, baseline?.acousticness),
      (
        s.toneInstrumentalness,
        profile.instrumentalness,
        baseline?.instrumentalness,
      ),
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        Semantics(
          liveRegion: true,
          child: DetailGrid(
            minWidth: 92,
            spacing: 30,
            children: [
              HistoryFigure(
                label: s.historyPlays,
                value: NumberFormat.decimalPattern(
                  verifiedHistoryDateLocale(context),
                ).format(hour.plays),
                size: 42,
              ),
              if (analyzed > 0 && bpm.isFinite && bpm > 0)
                HistoryFigure(
                  label: s.historyAvgBpm,
                  value: bpm.round().toString(),
                  size: 42,
                ),
              HistoryFigure(
                label: s.historyPlayedThrough,
                value: detailPercent(
                  hour.completedPlays * 100 / math.max(hour.plays, 1),
                ),
                size: 42,
              ),
            ],
          ),
        ),
        const SizedBox(height: 30),
        DetailLabel(s.historyHourSound),
        if (analyzed > 0)
          Text(
            '${s.historyAnalyzed} · $analyzed',
            style: m.type(12, color: m.muted),
          ),
        const SizedBox(height: 10),
        if (analyzed == 0)
          Text(s.historyNoTone)
        else
          DetailGrid(
            minWidth: 108,
            spacing: 16,
            children: [
              for (final (label, score, average) in tones)
                _Score(
                  label: label,
                  score: score,
                  average: compare ? average : null,
                ),
            ],
          ),
        if (tracks.isNotEmpty) ...[
          const SizedBox(height: 24),
          DetailLabel(s.historyTopTracks),
          const SizedBox(height: 10),
          HistoryTrackRanking(
            entries: [
              for (final track in tracks)
                RankedHistoryEntity(
                  kind: HistoryEntityKindSignal.track,
                  key: track.trackKey,
                  name: track.title,
                  artist: track.artist,
                  plays: track.plays,
                  listenedMs: track.listenedMs,
                  rank: track.rank,
                  coverArtUuid: track.coverArtUuid,
                  global: false,
                ),
            ],
          ),
        ],
      ],
    );
  }

  Widget _hourPane(BuildContext context, HistoryClockPayload report) {
    final s = S.of(context);
    final hour = _hour;
    final selected = report.selectedHour;
    final plays = report.hourlyPlays.elementAtOrNull(hour) ?? 0;
    // These controls provide large touch targets for the thinnest devices,
    // where one wedge on the dial can be narrower than a fingertip.
    Widget step(bool next) {
      final target = (hour + (next ? 1 : -1)) % 24;
      final label =
          '${next ? s.historyNextHour : s.historyPreviousHour} · ${formatHourLabel(target)}';
      return HistoryAction(
        label: label,
        tooltip: label,
        onPressed: () => _selectHour(target, reveal: false),
        child: SizedBox.square(
          dimension: 44,
          child: Icon(
            next ? Symbols.chevron_right : Symbols.chevron_left,
            size: 22,
          ),
        ),
      );
    }

    return DetailPane(
      key: _hourAnchor,
      title: s.historyAtHour(formatHourLabel(hour)),
      width: 460,
      children: [
        if (!HistoryStageLayoutScope.of(context).isHorizontal)
          Wrap(children: [step(false), step(true)]),
        if (plays == 0)
          Semantics(liveRegion: true, child: Text(s.historyNoHourPlays))
        else
          DetailLookup<HistorySelectedHourDetail>(
            key: ValueKey(hour),
            report: report,
            initial: selected?.hour == hour ? selected : null,
            load: () => _loadHour(hour),
            builder: _profile,
          ),
        if (HistoryStageLayoutScope.of(context).isHorizontal)
          Wrap(children: [step(false), step(true)]),
      ],
    );
  }

  Widget _dayparts(BuildContext context, HistoryClockPayload report) {
    final s = S.of(context);
    final parts = report.dayparts;
    final most = parts.reduce((a, b) => a.plays >= b.plays ? a : b);
    final m = HistoryMetro.of(context);

    Widget row(HistoryDaypartSummary part, HistoryRelatedEntityItem? lead) {
      final name = historyDaypartName(context, part);
      final range =
          '${formatHourLabel(part.startHour)}–${formatHourLabel(part.endHour)}';
      final share = detailPercent(part.sharePct);
      final count = s.historyPlaysCount(part.plays);
      final best = _busiest(report.hourlyPlays, part.startHour, part.endHour);
      final selected = _hour >= part.startHour && _hour <= part.endHour;
      final style = m.type(
        20,
        weight: FontWeight.w300,
        color: selected ? m.accent : m.secondary,
      );
      final caption = m.type(12, color: m.muted, tabular: true);
      return HistoryAction(
        label: [
          name,
          range,
          share,
          count,
          if (lead != null) ...[s.historyTopArtist, lead.name],
        ].join(' · '),
        hint: lead == null && part.plays > 0
            ? '${s.historyPeakHour} · ${formatHourLabel(best)}'
            : null,
        selected: selected,
        onPressed: () {
          if (lead == null) {
            _selectHour(best);
            return;
          }
          showHistoryEntity(
            HistoryEntityParameter(
              kind: HistoryEntityKindSignal.artist,
              key: lead.key,
              displayName: lead.name,
            ),
          );
        },
        child: LayoutBuilder(
          builder: (context, bounds) {
            final scale = MediaQuery.textScalerOf(context).scale(12) / 12;
            final time = Text(range, style: caption);
            final body = Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(name.toLowerCase(), style: style),
                Text(
                  lead?.name ?? count,
                  style: caption,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ],
            );
            final value = Text(share, style: style);
            if (bounds.maxWidth < 300 * scale) {
              return Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [time, body, value],
              );
            }
            return Row(
              crossAxisAlignment: CrossAxisAlignment.baseline,
              textBaseline: TextBaseline.alphabetic,
              spacing: 12,
              children: [
                SizedBox(width: 96 * scale, child: time),
                Expanded(child: body),
                value,
              ],
            );
          },
        ),
      );
    }

    return DetailPane(
      title: s.historyThroughDay,
      children: [
        DetailClaim(s.historyTopDaypart(historyDaypartName(context, most))),
        artistHighlights(
          HistoryArtistGrouping.dayparts,
          (artists) => Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 16,
            children: [
              for (var i = 0; i < parts.length; i++)
                HistoryEntrance(index: i, child: row(parts[i], artists[i])),
            ],
          ),
        ),
      ],
    );
  }

  @override
  List<Widget> sections(BuildContext context, HistoryClockPayload report) => [
    _dial(context, report),
    _hourPane(context, report),
    if (report.dayparts.isNotEmpty) _dayparts(context, report),
  ];
}

class _Score extends StatelessWidget {
  const _Score({
    required this.label,
    required this.score,
    required this.average,
  });

  final String label;
  final double score;
  final double? average;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final base = average;
    final current = score.isFinite ? (score * 100).round() : null;
    final previous = base != null && base.isFinite
        ? (base * 100).round()
        : null;
    final delta = previous != null && current != null
        ? current - previous
        : null;
    final description = [
      label,
      current == null ? '—' : '$current%',
      if (previous != null) '${S.of(context).historyAverage} $previous%',
    ].join(', ');
    return Semantics(
      label: description,
      excludeSemantics: true,
      child: Tooltip(
        message: description,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            FittedBox(
              fit: BoxFit.scaleDown,
              alignment: AlignmentDirectional.centerStart,
              child: DetailLabel(label),
            ),
            FittedBox(
              fit: BoxFit.scaleDown,
              alignment: AlignmentDirectional.centerStart,
              child: Row(
                mainAxisSize: MainAxisSize.min,
                spacing: 8,
                crossAxisAlignment: CrossAxisAlignment.baseline,
                textBaseline: TextBaseline.alphabetic,
                children: [
                  Text(
                    current?.toString() ?? '—',
                    style: m.type(
                      42,
                      weight: FontWeight.w200,
                      height: 1.05,
                      tabular: true,
                    ),
                  ),
                  if (delta != null)
                    Text(
                      delta.abs() <= 1
                          ? '±0'
                          : delta > 0
                          ? '+$delta'
                          : '−${-delta}',
                      style: m.type(
                        15,
                        weight: FontWeight.w600,
                        tabular: true,
                        color: delta.abs() <= 1
                            ? m.secondary
                            : delta > 0
                            ? m.accent
                            : m.down,
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}
