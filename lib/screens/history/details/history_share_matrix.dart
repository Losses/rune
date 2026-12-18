import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart' show DateFormat;

import '../../../bindings/bindings.dart';
import '../../../utils/l10n.dart';
import '../widgets/history_charts.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';
import 'history_detail_widgets.dart';
import 'history_volumes.dart';

/// Aggregates mapped plays once. Empty days remain visible, and multi-year
/// histories use annual columns without losing the monthly seasonal totals.
class HistoryWorldSeries {
  HistoryWorldSeries(HistoryTastePayload report, HistoryRange? range)
    : this._fromSlices(
        report.soundWorlds,
        report.previousSoundWorlds,
        report.soundWorldTimeline,
        range,
      );

  /// Reuse the overview's aggregation without another deep-page query.
  HistoryWorldSeries.fromOverview(
    HistoryOverviewLazyResponse data,
    HistoryRange? range,
  ) : this._fromSlices(
        data.soundWorldShares,
        data.previousSoundWorldShares,
        data.soundWorldTimeline,
        range,
      );

  HistoryWorldSeries._fromSlices(
    List<HistorySoundWorldShare> shares,
    List<HistorySoundWorldShare> previous,
    List<HistorySoundWorldTimeBucket> slices,
    HistoryRange? range,
  ) {
    previousShares = {for (final w in previous) w.sectorId: w.sharePct};
    final current = {for (final w in shares) w.sectorId: w};
    mappedPlays = current.values.fold(0, (sum, w) => sum + w.plays);
    if (current.isNotEmpty) {
      for (final world in previous) {
        current.putIfAbsent(
          world.sectorId,
          () => HistorySoundWorldShare(
            sectorId: world.sectorId,
            plays: 0,
            listenedMs: 0,
            sharePct: 0,
          ),
        );
      }
    }
    worlds = current.values.toList()
      ..sort((a, b) => b.plays.compareTo(a.plays));
    largestGain = historyWorldGain(worlds, previousShares);
    daily = slices.firstOrNull?.bucketLabel.length == 10;
    DateTime? date(String text) =>
        parseCalendarDateUtc(text.length == 7 ? '$text-01' : text);
    final from = range?.start ?? date(slices.firstOrNull?.bucketLabel ?? '');
    final to = range?.end ?? date(slices.lastOrNull?.bucketLabel ?? '');
    annual =
        from != null &&
        to != null &&
        (to.year - from.year) * 12 + to.month - from.month >= 36;
    DateTime key(DateTime value) => annual
        ? DateTime.utc(value.year)
        : daily
        ? value
        : DateTime.utc(value.year, value.month);
    final buckets = <DateTime, Map<String, int>>{};
    if (from != null && to != null && to.year - from.year < 120) {
      for (var day = key(from); !day.isAfter(to);) {
        buckets[day] = {};
        day = annual
            ? DateTime.utc(day.year + 1)
            : daily
            ? day.add(const Duration(days: 1))
            : DateTime.utc(day.year, day.month + 1);
      }
    }
    for (final slice in slices) {
      final day = date(slice.bucketLabel);
      if (day == null) continue;
      final season = switch (day.month) {
        >= 3 && <= 5 => 'Spring',
        >= 6 && <= 8 => 'Summer',
        >= 9 && <= 11 => 'Autumn',
        _ => 'Winter',
      };
      final group = seasons[season] ??= {};
      final bucket = buckets[key(day)] ??= {};
      for (final w in slice.sectors) {
        group[w.sectorId] = (group[w.sectorId] ?? 0) + w.plays;
        bucket[w.sectorId] = (bucket[w.sectorId] ?? 0) + w.plays;
      }
    }
    dates = buckets.keys.toList()..sort();
    totals = [
      for (final date in dates) buckets[date]!.values.fold(0, (a, b) => a + b),
    ];
    for (final world in worlds) {
      final values = [
        for (final (i, date) in dates.indexed)
          totals[i] == 0
              ? 0.0
              : (buckets[date]![world.sectorId] ?? 0) / totals[i],
      ];
      fractions[world.sectorId] = values;
      maximum = values.fold(maximum, math.max);
    }
  }

  late final bool daily;
  late final bool annual;
  late final List<HistorySoundWorldShare> worlds;
  late final Map<String, double> previousShares;
  late final List<DateTime> dates;
  late final List<int> totals;
  late final int mappedPlays;
  final seasons = <String, Map<String, int>>{};
  final fractions = <String, List<double>>{};
  ({String id, double points})? largestGain;
  double maximum = 0;
}

/// Each time slice's square area encodes the share of plays in one sector.
/// One adjustable control per row gives keyboard and spoken access to dates.
class HistoryShareMatrix extends StatefulWidget {
  const HistoryShareMatrix({super.key, required this.series, this.height});

  final HistoryWorldSeries series;

  /// The preferred chart area. A report uses the remaining pane height.
  final double? height;

  @override
  State<HistoryShareMatrix> createState() => _HistoryShareMatrixState();
}

class _HistoryShareMatrixState extends State<HistoryShareMatrix> {
  final _hovered = ValueNotifier<String?>(null);

  @override
  void dispose() {
    _hovered.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final series = widget.series;
    final locale = verifiedHistoryDateLocale(context);
    final long = series.annual
        ? DateFormat.y(locale)
        : series.daily
        ? DateFormat.yMMMEd(locale)
        : DateFormat.yMMMM(locale);
    final short = series.annual
        ? DateFormat.y(locale)
        : series.daily
        ? DateFormat.d(locale)
        : DateFormat.MMM(locale);
    final dates = series.dates;
    final labels = [for (final d in dates) long.format(d)];
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final ink = m.ink;
    final grid = m.highContrast ? m.hairline : m.tile;
    final scale = MediaQuery.textScalerOf(context).scale(12) / 12;
    final layout = HistoryStageLayoutScope.of(context);
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    final motion = reduced ? Duration.zero : const Duration(milliseconds: 160);
    Widget row(HistorySoundWorldShare world, double side, double plotWidth) {
      final id = world.sectorId;
      final name = historyWorldName(context, id);
      final color = historyWorldColor(
        context,
        id,
        role: HistoryWorldRole.dataMark,
      );
      final previous = series.previousShares[id] ?? 0;
      final values = series.fractions[id]!;
      final delta = (world.sharePct - previous).round();
      final summary = [
        name,
        formatPercent(world.sharePct),
        s.historyPlaysCount(world.plays),
        historySpokenDuration(context, world.listenedMs),
        if (series.previousShares.isNotEmpty)
          '${s.historyPreviousPeriod} ${formatPercent(previous)}',
      ].join(' · ');
      return MouseRegion(
        onEnter: (_) => _hovered.value = id,
        onExit: (_) {
          if (_hovered.value == id) _hovered.value = null;
        },
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Semantics(
              label: summary,
              excludeSemantics: true,
              child: Tooltip(
                message: summary,
                child: Wrap(
                  spacing: 8,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Text(
                      name.toUpperCase(),
                      style: m.type(
                        11,
                        weight: FontWeight.w600,
                        tracking: .1,
                        color: m.muted,
                        height: 13 / 11,
                      ),
                    ),
                    Text(
                      detailPercent(world.sharePct),
                      style: m.type(
                        12,
                        weight: FontWeight.w600,
                        tabular: true,
                        height: 13 / 12,
                      ),
                    ),
                    if (series.previousShares.isNotEmpty && delta != 0)
                      Text(
                        '${delta > 0 ? '+' : '−'}${delta.abs()}',
                        style: m.type(
                          11,
                          color: delta > 0 ? m.accent : m.down,
                          weight: FontWeight.w600,
                          tabular: true,
                          height: 13 / 11,
                        ),
                      ),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 4),
            if (values.isNotEmpty)
              Align(
                alignment: AlignmentDirectional.centerStart,
                child: SizedBox(
                  width: plotWidth,
                  child: ValueListenableBuilder<String?>(
                    valueListenable: _hovered,
                    child: HistoryPlot(
                      label: name,
                      count: values.length,
                      height: side,
                      describe: (i) => [
                        labels[i],
                        formatPercent(100 * values[i]),
                        s.historyPlaysCount(
                          (values[i] * series.totals[i]).round(),
                        ),
                      ].join(' · '),
                      hitTest: (p, size) => size.width <= 0
                          ? null
                          : (p.dx * values.length / size.width).floor().clamp(
                              0,
                              values.length - 1,
                            ),
                      painter: (cursor) => _SharePainter(
                        values,
                        series.maximum,
                        cursor,
                        color,
                        ink,
                        grid,
                      ),
                    ),
                    builder: (context, active, child) => AnimatedOpacity(
                      duration: motion,
                      curve: HistoryMetro.ease,
                      opacity: active == null || active == id || m.highContrast
                          ? 1
                          : .25,
                      alwaysIncludeSemantics: true,
                      child: child,
                    ),
                  ),
                ),
              ),
          ],
        ),
      );
    }

    if (series.worlds.isEmpty) return const SizedBox.shrink();
    return LayoutBuilder(
      builder: (context, constraints) {
        final width = constraints.maxWidth;
        final count = math.max(1, dates.length);
        final room =
            (widget.height ?? (layout.chartHeight + 100).clamp(200.0, 620.0)) -
            26;
        final half = (series.worlds.length + 1) ~/ 2;
        // Compare one and two columns at the actual available height. A
        // square's area represents share, so preserve its aspect ratio.
        double fit(double width, int rows) => math.min(
          (width - 4 * (count - 1)) / count,
          room / rows - 26 * scale,
        );
        final single = fit(width, series.worlds.length);
        final pair = fit((width - 40) / 2, half);
        final columns =
            pair > single + 2 &&
                width >= 510 * scale &&
                half < series.worlds.length
            ? 2
            : 1;
        final available = columns == 1 ? width : (width - 40) / 2;
        final side = (columns == 1 ? single : pair).clamp(10.0, 64.0);
        final plotWidth = math.min(available, count * (side + 4) - 4);
        final showEnds = plotWidth < count * (series.annual ? 34 : 24) * scale;
        Widget tick(DateTime date) => Flexible(
          fit: showEnds ? FlexFit.loose : FlexFit.tight,
          child: FittedBox(
            fit: BoxFit.scaleDown,
            child: Text(
              short.format(date),
              style: m.type(12, color: m.muted, height: 1, tabular: true),
            ),
          ),
        );
        Widget column(Iterable<HistorySoundWorldShare> entries) => SizedBox(
          width: math.min(available, math.max(plotWidth, 220 * scale)),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 9,
            children: [
              for (final (i, world) in entries.indexed)
                HistoryEntrance(index: i, child: row(world, side, plotWidth)),
              if (dates.isNotEmpty)
                ExcludeSemantics(
                  child: Align(
                    alignment: AlignmentDirectional.centerStart,
                    child: SizedBox(
                      width: plotWidth,
                      child: Row(
                        mainAxisAlignment: MainAxisAlignment.spaceBetween,
                        children: [
                          if (showEnds && dates.length > 1) ...[
                            tick(dates.first),
                            tick(dates.last),
                          ] else
                            for (final date in dates) tick(date),
                        ],
                      ),
                    ),
                  ),
                ),
            ],
          ),
        );
        return Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 40,
          children: [
            if (columns == 1)
              column(series.worlds)
            else ...[
              column(series.worlds.take(half)),
              column(series.worlds.skip(half)),
            ],
          ],
        );
      },
    );
  }
}

class _SharePainter extends CustomPainter {
  const _SharePainter(
    this.values,
    this.maximum,
    this.cursor,
    this.color,
    this.ink,
    this.grid,
  );

  final List<double> values;
  final double maximum;
  final int? cursor;
  final Color color;
  final Color ink;
  final Color grid;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty || values.isEmpty) return;
    final step = size.width / values.length;
    final cell = math.min(step < 10 ? step * .88 : step - 4, size.height);
    final paint = Paint();
    for (var i = 0; i < values.length; i++) {
      final center = Offset((i + .5) * step, size.height / 2);
      final rect = Rect.fromCenter(center: center, width: cell, height: cell);
      canvas.drawRect(rect, paint..color = grid);
      if (values[i] > 0 && maximum > 0) {
        final side = cell * math.sqrt(values[i] / maximum);
        canvas.drawRect(
          Rect.fromCenter(center: center, width: side, height: side),
          paint..color = color,
        );
      }
      if (cursor == i) {
        canvas.drawRect(
          rect,
          Paint()
            ..style = PaintingStyle.stroke
            ..strokeWidth = 2
            ..color = ink,
        );
      }
    }
  }

  @override
  bool shouldRepaint(_SharePainter old) =>
      values != old.values ||
      maximum != old.maximum ||
      cursor != old.cursor ||
      color != old.color ||
      grid != old.grid ||
      ink != old.ink;
}
