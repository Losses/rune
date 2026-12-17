import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart' show DateFormat, NumberFormat;
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../utils/l10n.dart';
import '../details/history_detail_widgets.dart';
import '../widgets/history_charts.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';

part 'history_entity_charts.dart';

/// Whole percentages in the flyout use the same precision as chart labels.
String historyEntityPercent(int count, int total) =>
    total <= 0 ? '—' : '${(count * 100 / total).round()}%';

/// Common vertical rhythm for a flyout heading, optional finding and chart.
class HistoryEntitySection extends StatelessWidget {
  const HistoryEntitySection({
    super.key,
    required this.title,
    this.claim,
    required this.child,
  });

  final String title;
  final String? claim;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    return Padding(
      padding: const EdgeInsets.only(top: 38),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(
            header: true,
            child: Text(
              title.toLowerCase(),
              style: m.type(26, weight: FontWeight.w300, height: 1.1),
            ),
          ),
          const SizedBox(height: 6),
          if (claim != null) ...[
            Text(claim!, style: m.type(14, color: m.secondary, height: 1.45)),
            const SizedBox(height: 16),
          ],
          child,
        ],
      ),
    );
  }
}

String _period(BuildContext context, HistoryPeriodScope scope) =>
    switch (scope) {
      HistoryPeriodScopeYear(:final year) => DateFormat.y(
        verifiedHistoryDateLocale(context),
      ).format(DateTime.utc(year)),
      HistoryPeriodScopeMonth(:final year, :final month) => DateFormat.yMMMM(
        verifiedHistoryDateLocale(context),
      ).format(DateTime.utc(year, month)),
      _ => formatHistoryPeriodScope(context, scope).toLowerCase(),
    };

String _comparison(BuildContext context, HistoryPeriodScope scope) {
  final s = S.of(context);
  final today = parseCalendarDateUtc(
    context.read<HistoryScopeProvider?>()?.todayLocalDate,
  );
  final (period, partial) = switch (scope) {
    HistoryPeriodScopeYear(:final year) => (
      DateFormat.y(
        verifiedHistoryDateLocale(context),
      ).format(DateTime.utc(year - 1)),
      today?.year == year && (today?.month != 12 || today?.day != 31),
    ),
    HistoryPeriodScopeMonth(:final year, :final month) => (
      DateFormat.MMMM(
        verifiedHistoryDateLocale(context),
      ).format(DateTime.utc(year, month - 1)),
      today?.year == year && today?.month == month,
    ),
    _ => (s.historyPreviousPeriod.toLowerCase(), false),
  };
  return partial
      ? s.historyEntitySameDays(period)
      : s.historyComparedWith(period);
}

/// The hero count, period comparison, global rank, duration and listening share.
class HistoryEntityFigures extends StatelessWidget {
  const HistoryEntityFigures({
    super.key,
    required this.report,
    required this.scope,
    required this.rank,
  });

  final HistoryEntityFlyoutResponse report;
  final HistoryPeriodScope scope;
  final int? rank;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final previous = report.previousPlays;
    final total = NumberFormat.decimalPattern(
      verifiedHistoryDateLocale(context),
    ).format(report.plays);
    final period = _period(context, scope);
    final subtitle = s.historyEntityPlaysIn(period, report.plays);
    final kind = switch (report.entity.kind) {
      HistoryEntityKindSignal.artist => s.historyArtists,
      HistoryEntityKindSignal.album => s.historyAlbums,
      HistoryEntityKindSignal.track => s.historyTracks,
    };
    final share = report.plays > 0 && report.plays * 100 < report.periodPlays
        ? '<1%'
        : historyEntityPercent(report.plays, report.periodPlays);
    final minis = [
      _Mini(
        value: rank == null ? s.historyEntityUnranked : '#$rank',
        caption: s.historyEntityAmong(kind.toLowerCase()),
      ),
      _Mini(
        value: historyHours(context, report.listenedMs),
        spoken: historySpokenHours(context, report.listenedMs),
        caption: s.historyEntityListened,
      ),
      _Mini(value: share, caption: s.historyEntityShare),
    ];
    final scaler = MediaQuery.textScalerOf(context);
    return Padding(
      padding: const EdgeInsets.only(top: 26),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Semantics(
            container: true,
            excludeSemantics: true,
            // A period may begin with a year. Announce the complete date
            // and a localized count separately to keep the numbers distinct.
            label: '$period, ${s.historyPlaysCount(report.plays)}',
            child: Wrap(
              spacing: 12,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.end,
              children: [
                FittedBox(
                  fit: BoxFit.scaleDown,
                  child: Text(
                    total,
                    style: m.type(
                      64,
                      weight: FontWeight.w200,
                      height: 1,
                      tracking: -.03,
                      tabular: true,
                    ),
                  ),
                ),
                Padding(
                  padding: EdgeInsets.only(bottom: scaler.scale(3)),
                  child: Text(subtitle, style: m.type(15, color: m.secondary)),
                ),
              ],
            ),
          ),
          if (previous != null &&
              previous > 0 &&
              scope is! HistoryPeriodScopeAll)
            _Change(current: report.plays, previous: previous, scope: scope),
          const SizedBox(height: 18),
          LayoutBuilder(
            builder: (context, bounds) {
              final width = bounds.maxWidth;
              final side = (width - 32) / 3;
              final stack = side < scaler.scale(80);
              return Wrap(
                spacing: 16,
                runSpacing: 16,
                children: [
                  for (final mini in minis)
                    SizedBox(width: stack ? width : side, child: mini),
                ],
              );
            },
          ),
        ],
      ),
    );
  }
}

class _Change extends StatelessWidget {
  const _Change({
    required this.current,
    required this.previous,
    required this.scope,
  });
  final int current;
  final int previous;
  final HistoryPeriodScope scope;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final delta = (current - previous) * 100 / previous;
    final flat = delta.abs() < 1;
    final value = flat
        ? '±0%'
        : '${delta > 0 ? '+' : '−'}${delta.abs().round()}%';
    final color = flat
        ? m.secondary
        : delta > 0
        ? m.accent
        : m.down;
    final compared = _comparison(context, scope);
    return Semantics(
      container: true,
      excludeSemantics: true,
      label: '$value $compared, ${S.of(context).historyPlaysCount(previous)}',
      child: Padding(
        padding: const EdgeInsets.only(top: 4),
        child: Wrap(
          spacing: 6,
          crossAxisAlignment: WrapCrossAlignment.end,
          children: [
            Text(
              value,
              style: m.type(
                15,
                color: color,
                weight: FontWeight.w600,
                tabular: true,
              ),
            ),
            Text(compared, style: m.type(12, color: m.muted)),
          ],
        ),
      ),
    );
  }
}

class _Mini extends StatelessWidget {
  const _Mini({required this.value, required this.caption, this.spoken});
  final String value;
  final String caption;
  final String? spoken;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    return Semantics(
      container: true,
      excludeSemantics: true,
      label: '$caption, ${spoken ?? value}',
      child: DecoratedBox(
        decoration: BoxDecoration(
          border: Border(top: BorderSide(color: m.hairline)),
        ),
        child: Padding(
          padding: const EdgeInsets.only(top: 10),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              FittedBox(
                fit: BoxFit.scaleDown,
                child: Text(
                  value,
                  style: m.type(
                    26,
                    weight: FontWeight.w300,
                    height: 1,
                    tabular: true,
                  ),
                ),
              ),
              const SizedBox(height: 4),
              Text(caption, style: m.type(12, color: m.muted)),
            ],
          ),
        ),
      ),
    );
  }
}

typedef _Outcome = ({String label, int count, Color color});

/// Outcome counts, their proportions, and the four leading playback origins.
class HistoryEntityOutcomes extends StatelessWidget {
  const HistoryEntityOutcomes({
    super.key,
    required this.report,
    required this.color,
  });
  final HistoryEntityFlyoutResponse report;
  final Color color;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final parts = [
      (
        label: s.historyEntityFinished,
        count: report.completedPlays,
        color: m.accent,
      ),
      (
        label: s.historyEntityEarly,
        count: math.max(
          0,
          report.plays - report.completedPlays - report.skippedPlays,
        ),
        color: m.bar,
      ),
      (
        label: s.historySkipped.toLowerCase(),
        count: report.skippedPlays,
        color: m.down,
      ),
    ];
    final format = NumberFormat.decimalPattern(
      verifiedHistoryDateLocale(context),
    );
    return HistoryEntitySection(
      title: s.historyOutcomes,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          SizedBox(
            height: 14,
            child: Row(
              spacing: 2,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (final part in parts)
                  if (part.count > 0)
                    Expanded(
                      flex: part.count,
                      child: ColoredBox(color: part.color),
                    ),
              ],
            ),
          ),
          const SizedBox(height: 12),
          for (final part in parts)
            _OutcomeRow(
              part: part,
              value: format.format(part.count),
              share: historyEntityPercent(part.count, report.plays),
            ),
          if (report.sources.isNotEmpty) ...[
            Padding(
              padding: const EdgeInsets.only(top: 22, bottom: 8),
              child: Semantics(
                header: true,
                child: Text(
                  s.historyEntityPlayedFrom,
                  style: m.type(14, color: m.secondary),
                ),
              ),
            ),
            _Sources(report: report, color: color),
          ],
        ],
      ),
    );
  }
}

class _OutcomeRow extends StatelessWidget {
  const _OutcomeRow({
    required this.part,
    required this.value,
    required this.share,
  });
  final _Outcome part;
  final String value;
  final String share;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final scaler = MediaQuery.textScalerOf(context);
    final count = Text(
      value,
      textAlign: TextAlign.end,
      style: m.type(13, color: m.muted, tabular: true),
    );
    final percent = Text(
      share,
      textAlign: TextAlign.end,
      style: m.type(13, tabular: true),
    );
    final label = Row(
      children: [
        SizedBox.square(dimension: 10, child: ColoredBox(color: part.color)),
        const SizedBox(width: 12),
        Flexible(
          child: Text(part.label, style: m.type(13, color: m.secondary)),
        ),
      ],
    );
    return Semantics(
      container: true,
      excludeSemantics: true,
      label:
          '${part.label}, ${S.of(context).historyPlaysCount(part.count)}, $share',
      child: Container(
        constraints: const BoxConstraints(minHeight: 34),
        decoration: BoxDecoration(
          border: Border(bottom: BorderSide(color: m.hairline)),
        ),
        child: LayoutBuilder(
          builder: (context, bounds) {
            if (bounds.maxWidth < scaler.scale(255)) {
              return Padding(
                padding: const EdgeInsets.symmetric(vertical: 5),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    label,
                    Wrap(spacing: 10, children: [count, percent]),
                  ],
                ),
              );
            }
            return Row(
              spacing: 8,
              children: [
                Expanded(child: label),
                SizedBox(width: scaler.scale(50), child: count),
                SizedBox(width: scaler.scale(50), child: percent),
              ],
            );
          },
        ),
      ),
    );
  }
}

class _Sources extends StatelessWidget {
  const _Sources({required this.report, required this.color});
  final HistoryEntityFlyoutResponse report;
  final Color color;

  @override
  Widget build(BuildContext context) {
    final sources = report.sources
        .where((entry) => entry.plays > 0)
        .take(4)
        .toList();
    if (sources.isEmpty) return const SizedBox.shrink();
    final m = HistoryMetro.of(context);
    final minimum = MediaQuery.textScalerOf(context).scale(64);
    final count = sources.length;
    final cells = <Widget>[];
    for (final source in sources) {
      final first = identical(source, sources.first);
      final label = historySourceName(context, source.context);
      final share = historyEntityPercent(source.plays, report.plays);
      final background = first ? color : m.tile;
      final foreground = first
          ? (m.highContrast ? historyOnColor(background) : Colors.white)
          : m.ink;
      cells.add(
        Semantics(
          container: true,
          excludeSemantics: true,
          label:
              '$label, ${S.of(context).historyPlaysCount(source.plays)}, $share',
          child: Tooltip(
            message: label,
            child: Container(
              color: background,
              constraints: const BoxConstraints(minHeight: 64),
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              child: Column(
                mainAxisAlignment: MainAxisAlignment.end,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  FittedBox(
                    fit: BoxFit.scaleDown,
                    child: Text(
                      share,
                      style: m.type(
                        20,
                        weight: FontWeight.w300,
                        color: foreground,
                        tabular: true,
                      ),
                    ),
                  ),
                  const SizedBox(height: 2),
                  Text(
                    label,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: m.type(
                      11,
                      color: foreground.withValues(
                        alpha: m.highContrast ? 1 : .75,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
    }
    return LayoutBuilder(
      builder: (context, bounds) {
        final width = bounds.maxWidth;
        if (width < count * minimum + (count - 1) * 2) {
          final cols = ((width + 2) / (minimum + 2)).floor().clamp(1, count);
          final side = (width - 2 * (cols - 1)) / cols;
          return Wrap(
            spacing: 2,
            runSpacing: 2,
            children: [
              for (final cell in cells) SizedBox(width: side, child: cell),
            ],
          );
        }
        // Sources are sorted by descending plays. Reserve an equal minimum
        // for the small ones before recomputing proportions for the rest.
        var free = width - (count - 1) * 2;
        var plays = sources.fold(0, (n, source) => n + source.plays);
        final widths = List<double>.filled(count, 0);
        for (int i = count - 1; i > 0; i--) {
          widths[i] = math.max(minimum, free * sources[i].plays / plays);
          free -= widths[i];
          plays -= sources[i].plays;
        }
        widths[0] = free;
        return Row(
          spacing: 2,
          children: [
            for (int i = 0; i < count; i++)
              SizedBox(width: widths[i], child: cells[i]),
          ],
        );
      },
    );
  }
}
