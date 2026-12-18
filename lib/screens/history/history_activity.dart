import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import 'details/history_detail_state.dart';
import 'details/history_detail_widgets.dart';
import 'details/history_volumes.dart';
import 'details/history_week_heatmap.dart';
import 'history_route_parameters.dart';
import 'widgets/history_charts.dart';
import 'widgets/history_metro.dart';
import 'widgets/history_raw_widgets.dart';

/// Listening volume, the weekly heatmap and the longest recorded sessions.
class HistoryActivityPage extends StatefulWidget {
  const HistoryActivityPage({super.key});

  @override
  State<HistoryActivityPage> createState() => _HistoryActivityPageState();
}

class _HistoryActivityPageState
    extends HistoryDetailState<HistoryActivityPage, HistoryActivityPayload> {
  bool _byTime = false;

  @override
  String get reportTitle => S.of(context).historyListening;

  @override
  HistoryDeepPageKind get kind => const HistoryDeepPageKindActivity();

  @override
  HistoryActivityPayload unwrap(HistoryDeepPagePayload payload) =>
      (payload as HistoryDeepPagePayloadActivity).value;

  @override
  bool hasEntries(HistoryActivityPayload report) =>
      report.weekdayPlays + report.weekendPlays > 0;

  late HistoryVolumes _volumes;

  @override
  void onReportLoaded(HistoryActivityPayload data) {
    _volumes = HistoryVolumes(
      scope: activeScope!,
      todayLocalDate: today,
      days: data.days,
      previousDays: data.previousDays.isEmpty ? null : data.previousDays,
    );
  }

  Widget _volume(BuildContext context, HistoryActivityPayload report) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    final plays = report.weekdayPlays + report.weekendPlays;
    final ms = report.weekdayListenedMs + report.weekendListenedMs;
    final items = _volumes.items(context, byTime: _byTime);
    final previous = _volumes.previousValues(byTime: _byTime);
    final prior = previous?.fold<double>(0, (sum, value) => sum + value);
    final current = _byTime ? ms / Duration.millisecondsPerHour : plays;
    final strip = historyDetailStrip(context);
    final peak = _volumes.buckets.isEmpty
        ? null
        : _volumes.buckets.reduce(
            (a, b) => a.value(_byTime) >= b.value(_byTime) ? a : b,
          );
    final locale = verifiedHistoryDateLocale(context);
    final period = switch (activeScope) {
      HistoryPeriodScopeAll() => DateFormat.y(locale),
      HistoryPeriodScopeYear() => DateFormat.MMMM(locale),
      _ => DateFormat.MMMd(locale),
    };
    final reading = HistoryFigure(
      key: ValueKey(_byTime),
      value: _byTime
          ? historyHours(context, ms)
          : NumberFormat.decimalPattern(
              verifiedHistoryDateLocale(context),
            ).format(plays),
      spokenValue: _byTime ? historySpokenHours(context, ms) : null,
      label: _byTime ? s.historyListened : s.historyPlays,
      size: layout.heroSize,
    );
    return DetailPane(
      title: reportTitle,
      width: 620,
      summary: strip ? reading : null,
      children: [
        Wrap(
          spacing: 20,
          children: [
            for (final time in [false, true])
              HistoryAction(
                label: time ? s.historyHours : s.historyPlays,
                selected: time == _byTime,
                onPressed: () => setState(() => _byTime = time),
                child: Container(
                  constraints: const BoxConstraints(
                    minWidth: 44,
                    minHeight: 44,
                  ),
                  decoration: BoxDecoration(
                    border: Border(
                      bottom: BorderSide(
                        width: 2,
                        color: time == _byTime ? m.accent : Colors.transparent,
                      ),
                    ),
                  ),
                  padding: const EdgeInsets.only(top: 10, bottom: 4),
                  child: Text(
                    (time ? s.historyHours : s.historyPlays).toLowerCase(),
                    style: m.type(
                      15,
                      weight: m.highContrast || !m.dark
                          ? FontWeight.w600
                          : FontWeight.w400,
                      color: time == _byTime || !m.dark ? m.ink : m.secondary,
                    ),
                  ),
                ),
              ),
          ],
        ),
        if (!strip)
          DetailHeadline(
            key: ValueKey(_byTime),
            label: reading.label,
            value: reading.value,
            spokenValue: _byTime
                ? historySpokenHours(context, ms)
                : s.historyPlaysCount(plays),
            showLabel: false,
          ),
        if (prior != null && prior > 0)
          DetailDelta(
            '${detailChange((current - prior) / prior * 100)}%',
            negative: current < prior,
            reference: previousLabel(context),
          ),
        if (peak != null && peak.value(_byTime) > 0)
          DetailClaim(
            s.historyPeakReading(
              period.format(peak.start),
              _byTime
                  ? historyHours(context, peak.listenedMs)
                  : s.historyPlaysCount(peak.plays),
            ),
          ),
        HistoryColumns(
          label: _byTime ? s.historyListened : s.historyPlays,
          items: items,
          previous: previous,
          average: _volumes.average(byTime: _byTime),
          height: strip ? 100 : layout.chartHeight + 40,
          onSelected: (index) => _volumes.open(context, index),
        ),
      ],
    );
  }

  Widget _week(BuildContext context, HistoryActivityPayload report) {
    final s = S.of(context);
    final counts = report.heatmap7x24;
    final peak = counts.take(168).fold<int>(0, math.max);
    final slot = counts.indexOf(peak);
    final day = DateFormat.E(
      verifiedHistoryDateLocale(context),
    ).format(DateTime.utc(2024, 1, 1 + slot ~/ 24));
    final total = report.weekdayPlays + report.weekendPlays;
    return DetailPane(
      title: s.historyThroughWeek,
      width: 620,
      children: [
        if (peak > 0)
          DetailClaim(s.historyWeekPeak(day, formatHourLabel(slot % 24))),
        HistoryWeekHeatmap(
          plays: counts,
          onOpenHour: (hour) {
            context.read<HistoryScopeProvider>().setSelectedClockHour(hour);
            $push(historyClockRoute);
          },
        ),
        artistHighlights(
          HistoryArtistGrouping.week,
          (artists) => DetailGrid(
            minWidth: 150,
            spacing: 40,
            children: [
              for (final (label, count, duration, artist) in [
                (
                  s.historyWeekdays,
                  report.weekdayPlays,
                  report.weekdayListenedMs,
                  artists[0],
                ),
                (
                  s.historyWeekends,
                  report.weekendPlays,
                  report.weekendListenedMs,
                  artists[1],
                ),
              ])
                if (artist != null)
                  HistoryArtistHighlight(
                    artist: artist,
                    period: label,
                    share:
                        '${detailPercent(count * 100 / total)} ${s.historyOfTotalPlays}',
                  )
                else
                  HistoryFigure(
                    value: detailPercent(count * 100 / total),
                    label: label,
                    detail:
                        '${s.historyPlaysCount(count)} · ${historyHours(context, duration)}',
                    size: 32,
                  ),
            ],
          ),
        ),
      ],
    );
  }

  @override
  List<Widget> sections(BuildContext context, HistoryActivityPayload report) {
    final s = S.of(context);
    final sessions = report.longestSessions;
    final longest = sessions.fold<int>(
      1,
      (max, x) => math.max(max, x.listenedMs),
    );
    return [
      _volume(context, report),
      _week(context, report),
      DetailPane(
        title: s.historyLongestSessions,
        width: 480,
        children: [
          if (sessions.isEmpty)
            HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: s.historyNoSessions,
            )
          else ...[
            DetailClaim(
              s.historyLongestSession(
                historyHours(context, longest),
                historyDetailDate(
                  context,
                  sessions.first.localDate,
                  short: true,
                ),
                historyHours(context, report.medianSessionMs),
              ),
            ),
            for (var i = 0; i < sessions.length; i++)
              HistoryEntrance(
                index: i,
                child: _SessionRow(
                  key: ValueKey(sessions[i].sessionId),
                  session: sessions[i],
                  longest: longest,
                  typical: report.medianSessionMs,
                ),
              ),
          ],
        ],
      ),
    ];
  }
}

class _SessionRow extends StatefulWidget {
  const _SessionRow({
    super.key,
    required this.session,
    required this.longest,
    required this.typical,
  });

  final HistorySessionSummary session;
  final int longest;
  final int typical;

  @override
  State<_SessionRow> createState() => _SessionRowState();
}

class _SessionRowState extends State<_SessionRow> {
  bool _expanded = false;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final session = widget.session;
    final segments = session.segments;
    final m = HistoryMetro.of(context);
    final accent = m.accent;
    final date = historyDetailDate(context, session.localDate, short: true);
    final time =
        '${historyRecordedTime(session.startedAt)}–${historyRecordedTime(session.endedAt)}';
    final value = historyHours(context, session.listenedMs);
    final counts =
        '${s.historyPlaysCount(session.plays)} · ${s.historySkippedCount(session.skippedPlays)}';
    final interactive = segments.isNotEmpty;
    final strip = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        Wrap(
          alignment: WrapAlignment.spaceBetween,
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 6,
          children: [
            Text(
              date,
              style: m.type(
                14,
                color: widget.longest == session.listenedMs
                    ? m.ink
                    : m.secondary,
              ),
            ),
            Text(counts, style: m.type(12, color: m.muted)),
            if (interactive)
              Icon(
                _expanded ? Symbols.expand_less : Symbols.expand_more,
                size: 18,
              ),
          ],
        ),
        const SizedBox(height: 5),
        RepaintBoundary(
          child: CustomPaint(
            size: const Size(double.infinity, 28),
            painter: _SessionStrip(
              session: session,
              longest: widget.longest,
              typical: widget.typical,
              ink: m.bar,
              accent: accent,
              skipped: m.hairline,
              reference: m.muted,
            ),
          ),
        ),
        const SizedBox(height: 4),
        Text(
          '$time · $value',
          style: m.type(12, color: m.muted, tabular: true),
        ),
      ],
    );

    if (!interactive) return strip;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        HistoryAction(
          expanded: _expanded,
          label:
              '$date · $time · ${historySpokenHours(context, session.listenedMs)} · $counts',
          onPressed: () => setState(() => _expanded = !_expanded),
          child: strip,
        ),
        DetailDisclosure(
          child: !_expanded
              ? const SizedBox.shrink()
              : DetailPager(
                  itemCount: segments.length,
                  builder: (context, index) {
                    final segment = segments[index];
                    return DetailEntry(
                      entityKey: segment.trackKey,
                      title: segment.title,
                      artist: segment.artist,
                      detail:
                          '${historyRecordedTime(segment.startedAt)} · ${historyOutcomeName(context, segment.outcome)}',
                      value: historyDuration(context, segment.listenedMs),
                    );
                  },
                ),
        ),
      ],
    );
  }
}

class _SessionStrip extends CustomPainter {
  const _SessionStrip({
    required this.session,
    required this.longest,
    required this.typical,
    required this.ink,
    required this.accent,
    required this.skipped,
    required this.reference,
  });

  final HistorySessionSummary session;
  final int longest;
  final int typical;
  final Color ink;
  final Color accent;
  final Color skipped;
  final Color reference;

  @override
  void paint(Canvas canvas, Size size) {
    final scale = size.width / longest;
    final paint = Paint();
    final color = session.listenedMs == longest ? accent : ink;
    if (session.segments.isEmpty) {
      canvas.drawRect(
        Rect.fromLTWH(0, 2, session.listenedMs * scale, size.height - 4),
        paint..color = color,
      );
    }
    var x = 0.0;
    for (final segment in session.segments) {
      final next = math.min(x + segment.listenedMs * scale, size.width);
      if (next > x) {
        final skippedPlay = segment.outcome == HistoryPlayOutcome.skipped;
        canvas.drawRect(
          Rect.fromLTWH(x, 0, math.max(.5, next - x - 2), size.height),
          paint..color = skippedPlay ? skipped : color,
        );
      }
      x = next;
    }
    final median = (typical * scale).clamp(0.0, size.width);
    for (double y = 0; y < size.height; y += 6) {
      canvas.drawLine(
        Offset(median, y),
        Offset(median, y + 3),
        paint
          ..color = reference
          ..strokeWidth = 1,
      );
    }
  }

  @override
  bool shouldRepaint(_SessionStrip old) =>
      !identical(old.session, session) ||
      old.longest != longest ||
      old.typical != typical ||
      old.ink != ink ||
      old.accent != accent ||
      old.skipped != skipped ||
      old.reference != reference;
}
