import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart' show NumberFormat;

import '../../bindings/bindings.dart';
import '../../utils/l10n.dart';
import 'collection/history_artwork.dart';
import 'details/history_detail_state.dart';
import 'details/history_detail_widgets.dart';
import 'details/history_skip_positions.dart';
import 'history_entity_flyout.dart';
import 'history_route_parameters.dart';
import 'widgets/history_metro.dart';
import 'widgets/history_raw_widgets.dart';

/// Completion by source, skip positions and album listening habits.
class HistoryHabitsPage extends StatefulWidget {
  const HistoryHabitsPage({super.key});

  @override
  State<HistoryHabitsPage> createState() => _HistoryHabitsPageState();
}

class _HistoryHabitsPageState
    extends HistoryDetailState<HistoryHabitsPage, HistoryHabitsPayload> {
  HistoryPlaySourceContext? _expandedSource;

  @override
  String get reportTitle => S.of(context).historyFinishing;

  @override
  HistoryDeepPageKind get kind => const HistoryDeepPageKindHabits();

  @override
  HistoryHabitsPayload unwrap(HistoryDeepPagePayload payload) =>
      (payload as HistoryDeepPagePayloadHabits).value;

  @override
  bool hasEntries(HistoryHabitsPayload report) => report.total > 0;

  Widget _finishing(BuildContext context, HistoryHabitsPayload report) {
    final s = S.of(context);
    final sources = report.sourceWords.where((word) => word.plays > 0).toList()
      ..sort((a, b) => b.plays.compareTo(a.plays));
    final best = sources.isEmpty
        ? null
        : sources.reduce(
            (a, b) => a.completionRate >= b.completionRate ? a : b,
          );
    final layout = HistoryStageLayoutScope.of(context);
    double weight(HistorySourceWordStat word) =>
        math.sqrt(math.max(.5, word.plays * 100 / report.total));
    final weights = sources.fold<double>(0, (sum, x) => sum + weight(x));
    final size =
        ((layout.chartHeight - 30).clamp(160, 470) - 34) /
        (1.06 * math.max(1, weights));
    final priorTotal =
        report.previousPlayedThrough +
        report.previousPartial +
        report.previousSkipped;
    final delta = priorTotal == 0
        ? 0
        : (report.completionRate -
                  100 * report.previousPlayedThrough / priorTotal)
              .round();
    return DetailPane(
      title: reportTitle,
      width: 460,
      summary: HistoryFigure(
        value: detailPercent(report.completionRate),
        label: s.historyCompletionRate,
        size: layout.heroSize,
      ),
      children: [
        if (priorTotal > 0)
          DetailDelta(
            s.historyPointsDelta(detailChange(delta), delta.abs()),
            negative: delta < 0,
            reference: previousLabel(
              context,
              share: detailPercent(
                report.previousPlayedThrough * 100 / priorTotal,
              ),
            ),
          ),
        if (best != null) ...[
          DetailClaim(
            s.historyBestSource(
              historySourceName(context, best.context),
              detailPercent(best.completionRate),
            ),
          ),
          DetailLabel(s.historySources),
          Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            mainAxisSize: MainAxisSize.min,
            children: [
              for (final (index, source) in sources.indexed)
                HistoryEntrance(
                  key: ValueKey(source.context),
                  index: index,
                  child: _SourceWord(
                    source: source,
                    total: report.total,
                    leading: source == best,
                    size: (weight(source) * size).clamp(16, 120),
                    expanded: _expandedSource == source.context,
                    onPressed: () => setState(() {
                      _expandedSource = _expandedSource == source.context
                          ? null
                          : source.context;
                    }),
                  ),
                ),
            ],
          ),
        ],
      ],
    );
  }

  Widget _skips(BuildContext context, HistoryHabitsPayload report) {
    final s = S.of(context);
    final outcomes = [
      (
        s.historyPlayedThrough,
        report.playedThrough,
        report.previousPlayedThrough,
      ),
      (s.historyPartial, report.partial, report.previousPartial),
      (s.historySkipped, report.skipped, report.previousSkipped),
    ];
    return DetailPane(
      title: s.historySkips,
      width: 580,
      children: [
        DetailGrid(
          minWidth: 148,
          spacing: 28,
          maxColumns: 2,
          children: [
            HistoryFigure(
              value: '${report.skipped}',
              label: s.historySkips,
              size: 42,
            ),
            HistoryFigure(
              value: detailPercent(report.skipRate),
              label: s.historyOfTotalPlays,
              size: 42,
            ),
          ],
        ),
        if (report.skipped > 0) ...[
          HistorySkipCallouts(
            skipRoute: report.skipRoute,
            skipped: report.skipped,
          ),
          DetailLabel(s.historySkipPositions),
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: SizedBox(
              width: 540,
              child: HistoryEntrance(
                index: 1,
                child: HistorySkipPositions(
                  skipBand: report.skipBand,
                  skipped: report.skipped,
                ),
              ),
            ),
          ),
        ] else
          Text(s.historyNoSkips),
        DetailLabel(s.historyOutcomes),
        DetailGrid(
          spacing: 6,
          children: [
            for (final (name, plays, previous) in outcomes)
              _Outcome(
                name: name,
                count: plays,
                percent: (100 * plays / report.total).round(),
                previous: report.previous(context, previous),
                lead: name == s.historyPlayedThrough,
              ),
          ],
        ),
      ],
    );
  }

  Widget _albums(BuildContext context, HistoryHabitsPayload report) {
    final s = S.of(context);
    final albums = report.coverToCoverAlbums;
    return DetailPane(
      title: s.historyCoverToCover,
      children: [
        if (albums.isEmpty)
          Text(s.historyNoFullAlbums)
        else ...[
          DetailName(albums.first.title),
          DetailDelta(
            s.historyEntityFinishedShare(
              detailPercent(albums.first.completionRate),
            ),
          ),
          const SizedBox(height: 10),
          DetailPager(
            itemCount: albums.length,
            pageSize:
                ((HistoryStageLayoutScope.of(context).detailHeight - 300) ~/ 50)
                    .clamp(4, 6),
            builder: (context, i) =>
                _FinishAlbum(album: albums[i], lead: i == 0),
          ),
        ],
      ],
    );
  }

  @override
  List<Widget> sections(BuildContext context, HistoryHabitsPayload report) => [
    _finishing(context, report),
    _skips(context, report),
    _albums(context, report),
  ];
}

extension on HistoryHabitsPayload {
  int get total => playedThrough + partial + skipped;

  String? previous(BuildContext context, int count) {
    final previous = previousPlayedThrough + previousPartial + previousSkipped;
    if (previous <= 0) return null;
    return '${S.of(context).historyPreviousPeriod}, ${detailPercent(count * 100 / previous)}';
  }
}

/// The word's size represents starts. The filled part represents completions.
/// All values are repeated in text on demand and in the accessible name.
class _SourceWord extends StatelessWidget {
  const _SourceWord({
    required this.source,
    required this.total,
    required this.leading,
    required this.size,
    required this.expanded,
    required this.onPressed,
  });

  final HistorySourceWordStat source;
  final int total;
  final bool leading;

  final bool expanded;
  final VoidCallback onPressed;
  final double size;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final share = source.plays / total;
    final title = historySourceName(context, source.context);
    final label = [
      title,
      s.historyPlaysCount(source.plays),
      '${s.historyOfPlays}, ${formatPercent(share * 100)}',
      '${s.historyCompletionRate}, ${formatPercent(source.completionRate)}',
      s.historyCompletedRatio(source.completedPlays, source.plays),
    ].join(', ');
    final text = title.toLowerCase();
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    final stats = expanded
        ? _SourceStats(
            source: source,
            share: share,
            leading: leading,
            reduced: reduced,
          )
        : null;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        HistoryAction(
          label: label,
          tooltip: label,
          expanded: expanded,
          showHoverDecoration: false,
          pressure: false,
          onPressed: onPressed,
          child: LayoutBuilder(
            builder: (context, constraints) {
              final style = m.type(
                math.min(
                  size,
                  constraints.maxWidth / (.56 * math.max(1, text.length)),
                ),
                height: 1.06,
                weight: FontWeight.w600,
                tracking: -.03,
              );
              return Align(
                alignment: AlignmentDirectional.centerStart,
                heightFactor: 1,
                child: FittedBox(
                  fit: BoxFit.scaleDown,
                  alignment: AlignmentDirectional.centerStart,
                  child: Stack(
                    children: [
                      Text(text, style: style.copyWith(color: m.faint)),
                      ClipRect(
                        child: Align(
                          alignment: AlignmentDirectional.centerStart,
                          widthFactor: (source.completionRate / 100).clamp(
                            0,
                            1,
                          ),
                          child: Text(
                            text,
                            style: style.copyWith(
                              color: leading ? m.accent : m.ink,
                            ),
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
              );
            },
          ),
        ),
        // The source button already announces all the values as one control.
        ExcludeSemantics(
          child: reduced
              ? stats ?? const SizedBox.shrink()
              : AnimatedSwitcher(
                  duration: const Duration(milliseconds: 160),
                  switchInCurve: HistoryMetro.ease,
                  switchOutCurve: HistoryMetro.ease.flipped,
                  transitionBuilder: _reveal,
                  child: stats,
                ),
        ),
      ],
    );
  }

  static Widget _reveal(Widget child, Animation<double> progress) =>
      SizeTransition(
        sizeFactor: progress,
        alignment: AlignmentDirectional.topStart,
        child: child,
      );
}

class _SourceStats extends StatelessWidget {
  const _SourceStats({
    required this.source,
    required this.share,
    required this.leading,
    required this.reduced,
  });

  final HistorySourceWordStat source;
  final double share;
  final bool leading;
  final bool reduced;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final count = NumberFormat.decimalPattern(
      verifiedHistoryDateLocale(context),
    ).format(source.plays);
    final values = [
      (count, s.historyPlayUnit(source.plays)),
      ('${(share * 100).round()}', s.historyEntityShare),
      ('${source.completionRate.round()}', s.historyPlayedThrough),
    ];
    return Container(
      key: const ValueKey('history-source-statistics'),
      width: double.infinity,
      constraints: const BoxConstraints(minHeight: 60),
      margin: const EdgeInsets.only(top: 10, bottom: 16),
      child: Wrap(
        spacing: 32,
        runSpacing: 14,
        children: [
          for (final (index, (number, label)) in values.indexed)
            _enter(
              index,
              Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  FittedBox(
                    fit: BoxFit.scaleDown,
                    alignment: AlignmentDirectional.centerStart,
                    child: Text.rich(
                      TextSpan(
                        text: number,
                        children: [
                          if (index != 0)
                            TextSpan(
                              text: '%',
                              style: m.type(
                                18,
                                height: 1,
                                color: m.muted,
                                weight: FontWeight.w300,
                              ),
                            ),
                        ],
                      ),
                      style: m.type(
                        30,
                        height: 1,
                        tracking: -.02,
                        weight: FontWeight.w300,
                        tabular: true,
                        color: leading && index == 2 ? m.accent : m.ink,
                      ),
                    ),
                  ),
                  const SizedBox(height: 6),
                  Text(
                    label,
                    style: m.type(12, color: m.muted, height: 16 / 12),
                  ),
                ],
              ),
            ),
        ],
      ),
    );
  }

  Widget _enter(int index, Widget child) {
    if (reduced) return child;
    final delay = index * 40;
    return TweenAnimationBuilder<double>(
      tween: Tween(begin: 0, end: 260.0 + delay),
      duration: Duration(milliseconds: 260 + delay),
      builder: (context, time, child) {
        final elapsed = time - delay;
        double progress(int duration) =>
            HistoryMetro.ease.transform((elapsed / duration).clamp(0, 1));
        return Transform.translate(
          offset: Offset(24 * (1 - progress(260)), 0),
          child: Opacity(opacity: progress(160), child: child),
        );
      },
      child: child,
    );
  }
}

class _Outcome extends StatelessWidget {
  const _Outcome({
    required this.name,
    required this.count,
    required this.percent,
    required this.previous,
    required this.lead,
  });

  final String name;
  final int count;
  final int percent;
  final String? previous;
  final bool lead;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final ink = lead ? (historyOnColor(m.accentFill)) : m.ink;
    final caption = lead ? ink : m.muted;
    final description = [
      name,
      S.of(context).historyPlaysCount(count),
      '$percent%',
      ?previous,
    ].join(', ');
    return Semantics(
      label: description,
      excludeSemantics: true,
      child: Tooltip(
        message: description,
        child: Container(
          color: lead ? m.accentFill : m.tile,
          padding: const EdgeInsets.fromLTRB(8, 8, 8, 7),
          constraints: const BoxConstraints(minHeight: 84),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            crossAxisAlignment: CrossAxisAlignment.start,
            spacing: 4,
            children: [
              Text(
                name,
                style: m.type(12, color: ink, height: 16 / 12),
              ),
              FittedBox(
                fit: BoxFit.scaleDown,
                child: Text.rich(
                  TextSpan(
                    text: '$percent',
                    children: [
                      TextSpan(
                        text: '%',
                        style: m.type(
                          14,
                          color: ink,
                          weight: FontWeight.w300,
                          height: 1,
                        ),
                      ),
                    ],
                  ),
                  style: m.type(
                    30,
                    weight: FontWeight.w200,
                    height: 1,
                    tabular: true,
                    color: ink,
                  ),
                ),
              ),
              if (previous != null)
                Text(
                  previous!,
                  style: m.type(11, color: caption, height: 1.25),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _FinishAlbum extends StatelessWidget {
  const _FinishAlbum({required this.album, required this.lead});
  final HistoryCoverToCoverAlbum album;
  final bool lead;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final rate = detailPercent(album.completionRate);
    final description = [
      album.title,
      album.artist,
      s.historyCompletedRatio(album.completedPlays, album.plays),
      rate,
    ].join(', ');
    return HistoryAction(
      label: description,
      tooltip: description,
      onPressed: () => showHistoryEntity(
        HistoryEntityParameter(
          kind: HistoryEntityKindSignal.album,
          key: album.albumKey,
          displayName: album.title,
          contextNote: album.artist,
        ),
      ),
      child: LayoutBuilder(
        builder: (context, bounds) {
          final compact =
              bounds.maxWidth < MediaQuery.textScalerOf(context).scale(255);
          final caption = m.type(11, color: m.muted);
          final info = Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            mainAxisSize: MainAxisSize.min,
            spacing: 4,
            children: [
              Text(
                album.title,
                style: m.type(14),
                maxLines: compact ? 2 : 1,
                overflow: TextOverflow.ellipsis,
              ),
              Text(
                '${album.artist}, ${s.historyPlaysCount(album.plays)}',
                style: caption,
                maxLines: compact ? 2 : 1,
                overflow: TextOverflow.ellipsis,
              ),
              Container(
                height: 3,
                color: m.hairline,
                child: FractionallySizedBox(
                  alignment: AlignmentDirectional.centerStart,
                  widthFactor: (album.completionRate / 100).clamp(0, 1),
                  child: ColoredBox(color: lead ? m.accent : m.bar),
                ),
              ),
            ],
          );
          final value = Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: compact
                ? CrossAxisAlignment.start
                : CrossAxisAlignment.end,
            children: [
              FittedBox(
                fit: BoxFit.scaleDown,
                child: Text(
                  rate,
                  style: m.type(
                    23,
                    height: 1,
                    weight: FontWeight.w300,
                    color: lead ? m.accent : m.secondary,
                    tabular: true,
                  ),
                ),
              ),
              Text(
                s.historyEntityFinished.toUpperCase(),
                style: m.type(10, color: m.muted, tracking: .06),
              ),
            ],
          );
          return Padding(
            padding: const EdgeInsets.symmetric(vertical: 10),
            child: compact
                ? Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    spacing: 8,
                    children: [info, value],
                  )
                : Row(
                    spacing: 10,
                    children: [
                      HistoryArtwork(
                        title: album.title,
                        artist: album.artist,
                        entityKey: album.albumKey,
                        kind: HistoryEntityKindSignal.album,
                        size: 38,
                      ),
                      Expanded(child: info),
                      SizedBox(
                        width: MediaQuery.textScalerOf(context).scale(64),
                        child: value,
                      ),
                    ],
                  ),
          );
        },
      ),
    );
  }
}
