import 'dart:async';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart'
    show defaultTargetPlatform, listEquals, visibleForTesting;
import 'package:intl/intl.dart' show DateFormat, NumberFormat;
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart' hide listEquals;
import '../../../providers/history_scope.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/section/section_container.dart';
import '../collection/history_artwork.dart';
import '../collection/history_rankings.dart';
import '../details/history_detail_widgets.dart';
import '../details/history_share_matrix.dart';
import '../details/history_skip_positions.dart';
import '../details/history_volumes.dart';
import '../history_route_parameters.dart';
import '../widgets/cosmos_preview.dart';
import '../widgets/history_charts.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';

part 'history_top_tiles.dart';
part 'history_distribution.dart';
part 'history_compact.dart';

String _percent(num count, num total) =>
    total <= 0 ? '—' : '${(100 * count / total).round()}%';

String? _sharePercent(num count, num total) =>
    total <= 0 || count > total ? null : _percent(count, total);

/// A period snapshot. Core panes retain their identity and keyboard focus
/// when the secondary aggregates become available.
class HistoryOverview extends StatelessWidget {
  const HistoryOverview({
    super.key,
    required this.scope,
    required this.todayLocalDate,
    required this.core,
    this.breakdown,
    this.onRefresh,
    this.revision = 0,
    this.refreshing = false,
    this.refreshError,
    this.pending = const HistoryRawStateBanner(isLoading: true),
  });

  final HistoryPeriodScope scope;
  final String todayLocalDate;
  final HistoryOverviewCoreResponse core;
  final HistoryOverviewLazyResponse? breakdown;
  final Widget pending;
  final VoidCallback? onRefresh;
  final int revision;
  final bool refreshing;
  final Object? refreshError;

  void _charts([HistoryEntityKindSignal? kind]) =>
      $push(historyTopChartsRoute, arguments: kind);

  void _timeline(BuildContext context) {
    final end = parseCalendarDateUtc(core.resolvedRange.current?.endDate);
    $push(
      historyTimelineRoute,
      arguments: HistoryTimelineParameter(
        year:
            end?.year ??
            parseCalendarDateUtc(breakdown?.days.lastOrNull?.localDate)?.year,
        focusDate:
            scope is HistoryPeriodScopeMonth || scope is HistoryPeriodScopeWeek
            ? breakdown?.days.lastOrNull?.localDate ??
                  core.resolvedRange.current?.endDate
            : null,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return HistoryStageScrollView(
      builder: (context, horizontal) {
        final layout = HistoryStageLayoutScope.of(context);
        final height = layout.availableHeight;
        final small =
            !horizontal &&
            (layout.paneWidth < 158 ||
                MediaQuery.sizeOf(context).height <= 240);
        if (small) return _compactPanes(context, this);
        final contentHeight = math.max(
          0.0,
          height - HistoryStageSection.headingMetrics(context).slot,
        );
        final tile = ((layout.viewportHeight - 100) / 3).floor().clamp(
          110,
          180,
        );
        final artSide = horizontal
            ? math.max(180.0, math.min(tile * 3.0 + 20, contentHeight))
            : layout.paneWidth;
        final data = breakdown;
        final coverHeight = horizontal
            ? math.max(1.0, contentHeight)
            : (layout.paneWidth * .84).clamp(200.0, 420.0);

        Widget section(
          String title,
          VoidCallback open,
          double width,
          Widget child, {
          bool isCosmosHero = false,
        }) {
          final sectionWidget = HistoryStageSection(
            title: title,
            onTitleTap: open,
            width: width,
            desktopOrientation: SectionTitleOrientation.horizontal,
            child: child,
          );
          if (isCosmosHero) return sectionWidget;
          return _OverviewCosmosDepartureFade(child: sectionWidget);
        }

        return [
          section(
            s.historyListening,
            () => $push(historyActivityRoute),
            400,
            _listening(context),
          ),
          section(
            s.historyTopCharts,
            _charts,
            artSide,
            _VisibleTiles(
              child: _TopTiles(core: core, side: artSide, scope: scope),
            ),
          ),
          section(
            s.historyCosmos,
            () => $push(historyCosmosRoute),
            560,
            HistoryEntrance(
              horizontal: horizontal,
              child: SizedBox(
                width: horizontal ? 560 : double.infinity,
                height: coverHeight,
                child: MergeSemantics(
                  child: HistoryAction(
                    label: s.historyOpenCosmos,
                    showHoverDecoration: false,
                    reveal: true,
                    includeChildSemantics: true,
                    onPressed: () => $push(historyCosmosRoute),
                    child: HistoryCosmosPreview(
                      key: ValueKey(revision),
                      scope: scope,
                      todayLocalDate: todayLocalDate,
                      tracks: core.topTracks,
                      litTracks: core.uniqueTracks,
                    ),
                  ),
                ),
              ),
            ),
            isCosmosHero: true,
          ),
          section(
            s.historyTopTracks,
            () => _charts(HistoryEntityKindSignal.track),
            380,
            _tracks(context),
          ),
          section(
            s.historySpread,
            () => _charts(HistoryEntityKindSignal.artist),
            380,
            _Distribution(
              core: core,
              previousPeriod: _previousName(context),
              period: formatHistoryPeriodScope(context, scope),
            ),
          ),
          if (data != null) ...[
            section(
              s.historyCalendar,
              () => $push(historyCalendarRoute),
              420,
              _calendar(context, data),
            ),
            section(
              s.historyClock,
              () => $push(historyClockRoute),
              480,
              _clock(context, data),
            ),
            section(
              s.historyTaste,
              () => $push(historyTasteRoute),
              460,
              _taste(context, data),
            ),
            section(
              s.historyHabits,
              () => $push(historyHabitsRoute),
              420,
              _habits(context, data),
            ),
          ],
        ];
      },
    );
  }

  String _comparison(BuildContext context, HistoryDateRange previous) {
    final s = S.of(context);
    final first = parseCalendarDateUtc(previous.startDate);
    final last = parseCalendarDateUtc(previous.endDate);
    if (first == null || last == null) return s.historyPreviousPeriod;
    final locale = verifiedHistoryDateLocale(context);
    if (scope is HistoryPeriodScopeYear) {
      return last.month == 12 && last.day == 31
          ? s.historyComparedWith(DateFormat.y(locale).format(first))
          : s.historySameDays('${first.year}');
    }
    if (scope is HistoryPeriodScopeMonth) {
      final name = DateFormat.yMMMM(locale).format(first);
      return last.day == DateTime.utc(last.year, last.month + 1, 0).day
          ? s.historyComparedWith(name)
          : s.historySameDays(name);
    }
    final start = DateFormat.yMMMd(locale).format(first);
    final end =
        (first.year == last.year
                ? DateFormat.MMMd(locale)
                : DateFormat.yMMMd(locale))
            .format(last);
    return s.historyComparedWith(first == last ? start : '$start – $end');
  }

  Widget _listening(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    final locale = verifiedHistoryDateLocale(context);
    final fmt = NumberFormat.decimalPattern(locale);
    final data = breakdown;
    final comparison = core.resolvedRange.previous;
    final compact =
        layout.compact || (!layout.isHorizontal && layout.paneWidth < 370);
    final volumes = data == null
        ? null
        : HistoryVolumes(
            scope: scope,
            todayLocalDate: todayLocalDate,
            days: data.days,
            previousDays: comparison == null ? null : data.previousDays,
          );
    final monthly = scope is HistoryPeriodScopeMonth;
    final series = volumes?.items(context, byTime: monthly);
    final range = core.resolvedRange.current;
    final peak = volumes?.buckets.isNotEmpty == true
        ? volumes!.buckets.reduce(
            (a, b) => a.value(monthly) >= b.value(monthly) ? a : b,
          )
        : null;
    final elapsed = core.listenedMsDeltaPct;
    final sessions =
        data == null || data.previousSessions == 0 || comparison == null
        ? null
        : (data.totalSessions / data.previousSessions - 1) * 100;
    final scale = MediaQuery.textScalerOf(context).scale(16) / 16;
    final narrow = !layout.isHorizontal && layout.paneWidth < 350 * scale;
    final tight =
        compact ||
        narrow ||
        (fmt.format(core.plays) +
                    fmt.format(core.uniqueTracks) +
                    fmt.format(data?.totalSessions ?? 0))
                .length >
            12;
    final chartHeight = layout.isHorizontal
        ? layout.chartHeight
        : (layout.paneWidth * .62).clamp(110.0, 280.0);

    Widget metric(int count, String label, [double? delta]) => HistoryFigure(
      value: fmt.format(count),
      label: label,
      size: narrow
          ? 30
          : tight
          ? 34
          : 42,
      detail: delta == null ? null : _change(delta),
    );

    String caption(DateTime date) {
      final artist = data?.busiestArtist;
      if (scope is HistoryPeriodScopeYear) {
        final name = DateFormat.MMMM(locale).format(date);
        return artist == null
            ? s.historyBusiestMonth(name)
            : s.historyBusiestMonthBy(name, artist);
      }
      if (scope is HistoryPeriodScopeAll) {
        final name = DateFormat.y(locale).format(date);
        return artist == null
            ? s.historyBusiestYear(name)
            : s.historyBusiestYearBy(name, artist);
      }
      final name = DateFormat.MMMMEEEEd(locale).format(date);
      return artist == null ||
              scope is HistoryPeriodScopeCustom ||
              scope is HistoryPeriodScopeRollingDays
          ? s.historyBusiestDate(name)
          : s.historyBusiestDateBy(name, artist);
    }

    final content = HistoryRawPane(
      spacing: 0,
      children: [
        const SizedBox(height: 5),
        Semantics(
          label:
              '${s.historyListened}, ${historySpokenHours(context, core.listenedMs)}',
          excludeSemantics: true,
          child: FittedBox(
            fit: BoxFit.scaleDown,
            alignment: AlignmentDirectional.centerStart,
            child: Text(
              historyHours(context, core.listenedMs),
              maxLines: 1,
              style: m.type(
                compact ? 56 : 72,
                weight: FontWeight.w200,
                tracking: -.03,
                height: 1,
                tabular: true,
              ),
            ),
          ),
        ),
        SizedBox(height: compact ? 5 : 10),
        ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 20),
          child: comparison == null || elapsed == null
              ? null
              : DetailDelta(
                  _change(elapsed),
                  reference: _comparison(context, comparison),
                  negative: elapsed.round() < 0,
                  neutral: elapsed.abs() < 1 || elapsed.round() == 0,
                  spacing: 16,
                  height: 1.333,
                  mutedReference: true,
                ),
        ),
        SizedBox(height: compact ? 10 : 20),
        ConstrainedBox(
          constraints: BoxConstraints(minHeight: tight ? 78 : 86),
          child: Wrap(
            spacing: narrow
                ? 18
                : tight
                ? 26
                : 40,
            runSpacing: 12,
            children: [
              metric(
                core.plays,
                s.historyPlayUnit(core.plays),
                core.playsDeltaPct,
              ),
              metric(
                core.uniqueTracks,
                core.uniqueTracks == 1 ? s.historyTrack : s.historyTracks,
              ),
              if (data != null)
                metric(
                  data.totalSessions,
                  s.historySessions(data.totalSessions),
                  sessions,
                ),
            ],
          ),
        ),
        const SizedBox(height: 30),
        if (volumes != null && series != null)
          HistoryEntrance(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (peak != null) ...[
                  ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 380),
                    child: Text(
                      caption(peak.start),
                      style: m.type(
                        compact ? 17 : 20,
                        color: m.secondary,
                        weight: FontWeight.w300,
                        height: 1.35,
                      ),
                    ),
                  ),
                  SizedBox(height: compact ? 15 : 20),
                ],
                ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 360),
                  child: monthly && data != null && range != null
                      ? HistoryMonthGrid(
                          days: data.days,
                          month: parseCalendarDateUtc(range.startDate),
                          firstDay: parseCalendarDateUtc(range.startDate)?.day,
                          lastDay: parseCalendarDateUtc(range.endDate)?.day,
                          selected: peak == null
                              ? null
                              : formatLocalDate(peak.start),
                          onSelected: (date) => $push(
                            historyCalendarRoute,
                            arguments: HistoryCalendarParameter(
                              selectedDate: date,
                            ),
                          ),
                          showTitle: false,
                          maxGridHeight: math.max(114, chartHeight),
                        )
                      : HistoryColumns(
                          items: [
                            for (final item in series)
                              (
                                label:
                                    scope is HistoryPeriodScopeYear &&
                                        locale.startsWith('en')
                                    ? item.label.characters.first
                                    : item.label,
                                description: item.description,
                                value: item.value,
                              ),
                          ],
                          label: s.historyPlays,
                          height: math.max(76, chartHeight),
                          formatValue: fmt.format,
                          onSelected: (i) => volumes.open(context, i),
                        ),
                ),
              ],
            ),
          )
        else
          pending,
        if (!layout.isHorizontal)
          Row(
            children: [
              Expanded(
                child: HistoryAction(
                  label: s.historyOpenTimeline,
                  onPressed: () => _timeline(context),
                  child: Align(
                    alignment: AlignmentDirectional.centerStart,
                    child: Text(
                      s.historyTimeline,
                      style: m.type(16, color: m.secondary),
                    ),
                  ),
                ),
              ),
              if (onRefresh != null) _refreshButton(context),
            ],
          ),
        if (refreshError != null)
          HistoryRawStateBanner(error: refreshError, onRetry: onRefresh),
      ],
    );
    if (!layout.isHorizontal || onRefresh == null) return content;
    return _RefreshOnIntent(
      button: _refreshButton(context),
      visible: refreshing || refreshError != null,
      child: content,
    );
  }

  Widget _refreshButton(BuildContext context) {
    final s = S.of(context);
    return HistoryAction(
      label: refreshing ? s.historyLoading : s.refresh,
      onPressed: onRefresh!,
      tooltip: s.refresh,
      child: SizedBox.square(
        dimension: 44,
        child: refreshing
            ? const Center(
                child: SizedBox.square(
                  dimension: 18,
                  child: ProgressRing(strokeWidth: 2.5),
                ),
              )
            : const Icon(Symbols.refresh, size: 20),
      ),
    );
  }

  String? _previousName(BuildContext context) {
    final start = parseCalendarDateUtc(core.resolvedRange.previous?.startDate);
    if (start == null) return null;
    final locale = verifiedHistoryDateLocale(context);
    return switch (scope) {
      HistoryPeriodScopeYear() => DateFormat.y(locale).format(start),
      HistoryPeriodScopeMonth() => DateFormat.yMMMM(locale).format(start),
      _ => S.of(context).historyPreviousPeriod,
    };
  }

  Widget _tracks(BuildContext context) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    final scale = math.max(1, MediaQuery.textScalerOf(context).scale(14) / 14);
    final rowCount = ((layout.detailHeight - 220) / (54 * scale)).floor().clamp(
      5,
      10,
    );
    final tracks = core.topTracks.take(rowCount).toList(growable: false);
    final first = tracks.firstOrNull;
    if (first == null) {
      return HistoryRawStateBanner(
        isEmpty: true,
        emptyMessage: s.historyNoActivity,
      );
    }
    final prior = _previousName(context);
    final leaders = tracks.take(5);
    final top = leaders.fold<int>(0, (n, t) => n + t.plays);
    final newcomers = tracks.where((t) => t.rankDelta == null).length;
    final summary = [
      s.historyTracksClaim(first.title, s.historyPlaysCount(first.plays)),
      if (prior != null)
        switch (newcomers) {
          0 => s.historyTracksFamiliar(tracks.length, prior),
          1 when tracks.length == 1 => s.historyNewBadge,
          _ => s.historyTracksNew(newcomers, tracks.length, prior),
        },
    ].join(' ');
    return HistoryRawPane(
      spacing: 10,
      children: [
        DetailClaim(summary),
        HistoryTrackRanking(
          entries: [
            for (final t in tracks)
              RankedHistoryEntity(
                kind: HistoryEntityKindSignal.track,
                key: t.trackKey,
                name: t.title,
                artist: t.artist,
                album: t.album,
                coverArtUuid: t.coverArtUuid,
                rank: t.rank,
                plays: t.plays,
                listenedMs: t.listenedMs,
                delta: t.rankDelta,
                isNew: prior != null && t.rankDelta == null,
              ),
          ],
        ),
        if (_sharePercent(top, core.plays) case final share?)
          _Legend(
            [
              s.historyTracksLegend(share, leaders.length),
              if (prior != null) s.historyTracksMove(prior),
            ].join(', '),
          )
        else if (prior != null)
          _Legend(s.historyTracksMove(prior)),
      ],
    );
  }

  Widget _calendar(BuildContext context, HistoryOverviewLazyResponse data) {
    final s = S.of(context);
    final grouped = <DateTime, List<HistoryCalendarDayCell>>{};
    final counts = List<int>.filled(7, 0);
    final dates = data.days;
    final range = core.resolvedRange.current;
    final end = parseCalendarDateUtc(
      range?.endDate ?? dates.lastOrNull?.localDate,
    );
    final start = parseCalendarDateUtc(
      range?.startDate ?? dates.firstOrNull?.localDate,
    );
    if (start != null && end != null) {
      final year = scope is HistoryPeriodScopeYear;
      final count = year
          ? 12
          : (12 * (end.year - start.year) + end.month - start.month + 1).clamp(
              1,
              12,
            );
      for (var i = 0; i < count; i++) {
        grouped[year
                ? DateTime.utc(start.year, i + 1)
                : DateTime.utc(end.year, end.month + 1 - count + i)] =
            [];
      }
    }
    for (final day in dates) {
      final date = parseCalendarDateUtc(day.localDate);
      if (date == null) continue;
      grouped[DateTime.utc(date.year, date.month)]?.add(day);
      counts[date.weekday - 1] += day.plays;
    }

    final locale = verifiedHistoryDateLocale(context);
    final dayLabel = DateFormat.EEEE(locale);
    final busiest = counts.indexOf(counts.reduce(math.max));
    final previous = List<double>.filled(7, 0);
    for (final day in data.previousDays) {
      final date = parseCalendarDateUtc(day.localDate);
      if (date != null) previous[date.weekday - 1] += day.plays;
    }
    final weekday = DateFormat.E(locale);
    DateTime mondayBased(int i) => DateTime.utc(2024, 1, 1 + i);
    final span = start == null || end == null
        ? null
        : end.difference(start).inDays + 1;
    final layout = HistoryStageLayoutScope.of(context);
    final foot = layout.chartHeight;
    final multi = grouped.length > 1;
    final short = layout.compactDetail;
    final prior = core.resolvedRange.previous;
    String change(int n) =>
        '${n < 0
            ? "−"
            : n > 0
            ? "+"
            : "±"}${s.historyDaysCount(n.abs())}';
    final cell = foot >= 360
        ? 11.0
        : foot >= 280
        ? 10.0
        : foot >= 220
        ? 8.0
        : 6.0;
    return HistoryRawPane(
      spacing: 10,
      children: [
        Padding(
          padding: EdgeInsets.only(top: short ? 10 : 20),
          child: Wrap(
            spacing: short ? 26 : 40,
            runSpacing: 12,
            children: [
              HistoryFigure(
                value: '${data.activeDays}',
                denominator: span == null ? null : '$span',
                label: s.historyDaysMusic,
                detail: prior == null
                    ? null
                    : change(data.activeDays - data.previousDays.length),
                size: short ? 34 : 42,
              ),
              HistoryFigure(
                value: '${data.longestStreak}',
                label: s.historyDaysStreak,
                detail: prior == null
                    ? null
                    : change(data.longestStreak - data.previousLongestStreak),
                size: short ? 34 : 42,
              ),
            ],
          ),
        ),
        if (prior != null) _Legend(_comparison(context, prior)),
        DetailClaim(
          s.historyBusiestWeekday(dayLabel.format(mondayBased(busiest))),
        ),
        if (grouped.length == 1)
          HistoryMonthGrid(
            days: dates,
            maxGridHeight:
                (foot >= 300
                    ? 30
                    : foot >= 200
                    ? 24
                    : 18) *
                7.0,
            month: grouped.keys.first,
            firstDay: start?.day,
            lastDay: end?.day,
            onSelected: (date) => $push(
              historyCalendarRoute,
              arguments: HistoryCalendarParameter(selectedDate: date),
            ),
          )
        else if (grouped.isNotEmpty)
          DetailGrid(
            minWidth: 64,
            spacing: 8,
            maxColumns: 4,
            children: [
              for (final entry in grouped.entries)
                if (end != null && entry.key.isAfter(end))
                  ExcludeSemantics(
                    child: Opacity(
                      opacity: .35,
                      child: HistoryMonthGrid(
                        days: const [],
                        month: entry.key,
                        maxGridHeight: (cell + 2) * 6,
                        compact: true,
                      ),
                    ),
                  )
                else
                  HistoryAction(
                    label:
                        '${DateFormat.yMMMM(locale).format(entry.key)}, ${s.historyPlaysCount(entry.value.fold<int>(0, (v, day) => v + day.plays))}',
                    onPressed: () {
                      context.read<HistoryScopeProvider>().setScope(
                        HistoryPeriodScopeMonth(
                          year: entry.key.year,
                          month: entry.key.month,
                        ),
                      );
                      $push(historyCalendarRoute);
                    },
                    child: HistoryMonthGrid(
                      days: entry.value,
                      month: entry.key,
                      firstDay:
                          start != null &&
                              start.month == entry.key.month &&
                              start.year == entry.key.year
                          ? start.day
                          : null,
                      lastDay:
                          end != null &&
                              end.month == entry.key.month &&
                              end.year == entry.key.year
                          ? end.day
                          : null,
                      maxGridHeight: (cell + 2) * 6,
                      compact: true,
                    ),
                  ),
            ],
          ),
        if (foot >= 260 || !multi) ...[
          DetailLabel(s.historyWeekdayTitle),
          HistoryEntrance(
            index: 1,
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 380),
              child: HistoryColumns(
                label: s.historyThroughWeek,
                height: 76,
                selected: busiest,
                previous: prior == null ? null : previous,
                items: [
                  for (var i = 0; i < 7; i++)
                    (
                      label: locale.startsWith('en')
                          ? weekday.format(mondayBased(i)).characters.first
                          : weekday.format(mondayBased(i)),
                      description: [
                        dayLabel.format(mondayBased(i)),
                        s.historyPlaysCount(counts[i]),
                        if (prior != null)
                          '${s.historyPreviousPeriod}, ${s.historyPlaysCount(previous[i].toInt())}',
                      ].join(', '),
                      value: counts[i].toDouble(),
                    ),
                ],
              ),
            ),
          ),
        ],
      ],
    );
  }

  Widget _clock(BuildContext context, HistoryOverviewLazyResponse data) {
    final s = S.of(context);
    final hour = data.peakHour;
    final previous = data.previousPeakHour;
    final prior = _previousName(context);
    final layout = HistoryStageLayoutScope.of(context);
    final plays = s.historyPlaysCount(
      data.hourlyPlays.elementAtOrNull(hour) ?? 0,
    );
    final artist = data.peakArtist;
    // Use the shortest path round the clock, including midnight.
    final shift = previous == null ? 0 : (hour - previous + 12) % 24 - 12;
    return HistoryRawPane(
      spacing: 10,
      children: [
        DetailHeadline(value: formatHourLabel(hour), label: s.historyPeakHour),
        if (previous != null)
          DetailDelta(
            '${detailChange(shift)} ${s.historyHoursShort}',
            reference: prior == null
                ? s.historyComparedWith(formatHourLabel(previous))
                : s.historyPreviousShare(formatHourLabel(previous), prior),
            spoken: shift == 0
                ? s.historyPeakSame
                : shift < 0
                ? s.historyPeakEarlier(-shift, formatHourLabel(previous))
                : s.historyPeakLater(shift, formatHourLabel(previous)),
            neutral: true,
            spacing: 16,
            height: 1.333,
            mutedReference: true,
          ),
        DetailClaim(
          artist == null ? plays : s.historyHourLeading(artist, plays),
        ),
        HistoryEntrance(
          index: 1,
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 440),
            child: HistoryHourDial(
              hourlyPlays: data.hourlyPlays,
              height: layout.isHorizontal
                  ? (layout.detailHeight - 200).clamp(160.0, 440.0)
                  : layout.chartHeight.clamp(240.0, 440.0),
              onSelected: (h) {
                context.read<HistoryScopeProvider>().setSelectedClockHour(h);
                $push(historyClockRoute);
              },
            ),
          ),
        ),
      ],
    );
  }

  Widget _taste(BuildContext context, HistoryOverviewLazyResponse data) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    final series = HistoryWorldSeries.fromOverview(
      data,
      currentHistoryRange(scope, todayLocalDate),
    );
    final first = series.worlds.firstOrNull;
    if (first == null) {
      return HistoryRawStateBanner(
        isEmpty: true,
        emptyMessage: s.historyNoWorlds,
      );
    }
    final gain = series.largestGain;
    final prior = _previousName(context);
    return HistoryRawPane(
      spacing: 10,
      children: [
        Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            DetailLabel(s.historyWorldTop),
            const SizedBox(height: 5),
            DetailName(historyWorldName(context, first.sectorId)),
          ],
        ),
        DetailDelta(
          detailPercent(first.sharePct),
          reference: s.historyOfMappedPlays,
          neutral: true,
          spacing: 16,
          height: 1.333,
          mutedReference: true,
        ),
        DetailClaim(
          prior == null || series.previousShares.isEmpty
              ? s.historyPlaysCount(first.plays)
              : gain != null && gain.points > .5
              ? s.historyWorldIncreased(
                  historyWorldName(context, gain.id),
                  gain.points.round(),
                  prior,
                )
              : s.historyWorldSteady,
        ),
        HistoryEntrance(
          index: 1,
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 420),
            child: HistoryShareMatrix(
              series: series,
              height: layout.isHorizontal
                  ? (layout.detailHeight - 170).clamp(160.0, 480.0)
                  : layout.chartHeight.clamp(220.0, 480.0),
            ),
          ),
        ),
      ],
    );
  }

  Widget _habits(BuildContext context, HistoryOverviewLazyResponse data) {
    final s = S.of(context);
    void openHabits() => $push(historyHabitsRoute);
    final prior = _previousName(context);
    final completionRate = core.plays > 0
        ? core.completedPlays * 100 / core.plays
        : 0.0;

    return HistoryRawPane(
      spacing: 10,
      children: [
        DetailHeadline(
          value: detailPercent(completionRate),
          label: s.historyPlayedFully,
          spokenValue: s.historyCompletedRatio(core.completedPlays, core.plays),
        ),
        if (core.prevPlays > 0 && prior != null)
          DetailDelta.points(
            context,
            completionRate,
            core.prevCompletedPlays * 100 / core.prevPlays,
            prior,
          ),
        if (core.skippedPlays > 0) ...[
          HistorySkipCallouts(
            skipRoute: data.skipRoute,
            skipped: core.skippedPlays,
          ),
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: SizedBox(
              width: 380,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                mainAxisSize: MainAxisSize.min,
                children: [
                  MouseRegion(
                    cursor: SystemMouseCursors.click,
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      excludeFromSemantics: true,
                      onTap: openHabits,
                      child: Align(
                        alignment: AlignmentDirectional.centerStart,
                        child: DetailLabel(s.historySkippedWhere),
                      ),
                    ),
                  ),
                  HistoryEntrance(
                    index: 1,
                    child: HistorySkipPositions(
                      skipBand: data.skipBand,
                      skipped: core.skippedPlays,
                      height: 36,
                      onOpen: openHabits,
                    ),
                  ),
                ],
              ),
            ),
          ),
          _Legend(
            s.historySkipsInPlays(
              s.historySkippedCount(core.skippedPlays),
              s.historyPlaysCount(core.plays),
            ),
          ),
        ] else
          DetailClaim(s.historyNoSkips),
      ],
    );
  }
}

class _Legend extends StatelessWidget {
  const _Legend(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    return Text(text, style: m.type(12, color: m.muted));
  }
}

String _change(double delta) =>
    delta.abs() < 1 ? '±0%' : "${delta < 0 ? '−' : '+'}${delta.abs().round()}%";

/// Fades non-hero Overview sections out first on Cosmos push (Metro accelerate)
/// and returns them smoothly on pop without popping in abruptly.
class _OverviewCosmosDepartureFade extends StatelessWidget {
  const _OverviewCosmosDepartureFade({required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context) {
    final secondary = ModalRoute.of(context)?.secondaryAnimation;
    if (secondary == null) return child;
    return AnimatedBuilder(
      animation: secondary,
      child: child,
      builder: (context, child) {
        final t = secondary.value;
        final opacity = t <= 0.0
            ? 1.0
            : (1.0 -
                    HistoryMetro.exit.transform((t / 0.42).clamp(0.0, 1.0)))
                .clamp(0.0, 1.0);
        return Opacity(opacity: opacity, child: child);
      },
    );
  }
}

/// Keep the manual refresh available to keyboard and pointer users without
/// reserving another row below the listening chart.
class _RefreshOnIntent extends StatefulWidget {
  const _RefreshOnIntent({
    required this.button,
    required this.visible,
    required this.child,
  });
  final Widget button;
  final bool visible;
  final Widget child;

  @override
  State<_RefreshOnIntent> createState() => _RefreshOnIntentState();
}

class _RefreshOnIntentState extends State<_RefreshOnIntent> {
  bool hover = false;
  bool focus = false;

  @override
  Widget build(BuildContext context) {
    return Stack(
      children: [
        widget.child,
        PositionedDirectional(
          top: 0,
          end: 0,
          child: MouseRegion(
            onEnter: (_) => setState(() => hover = true),
            onExit: (_) => setState(() => hover = false),
            child: Focus(
              canRequestFocus: false,
              includeSemantics: false,
              onFocusChange: (v) => setState(() => focus = v),
              child: AnimatedOpacity(
                opacity:
                    hover ||
                        focus ||
                        widget.visible ||
                        defaultTargetPlatform == TargetPlatform.android ||
                        defaultTargetPlatform == TargetPlatform.iOS ||
                        MediaQuery.highContrastOf(context)
                    ? 1
                    : 0,
                alwaysIncludeSemantics: true,
                duration:
                    MediaQuery.disableAnimationsOf(context) ||
                        MediaQuery.accessibleNavigationOf(context)
                    ? Duration.zero
                    : const Duration(milliseconds: 140),
                child: widget.button,
              ),
            ),
          ),
        ),
      ],
    );
  }
}
