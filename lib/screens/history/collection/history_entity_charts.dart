part of 'history_entity_statistics.dart';

enum _Unit { day, week, month, year }

int _peak(Iterable<num> values) {
  var best = 0;
  num max = -1;
  for (final (i, value) in values.indexed) {
    if (value > max) {
      best = i;
      max = value;
    }
  }
  return best;
}

// Dates represent the recorded local calendar. UTC arithmetic keeps daylight
// saving transitions from creating an extra slot or collapsing adjacent days.
int _distance(DateTime from, DateTime to, _Unit unit) => switch (unit) {
  _Unit.day => to.difference(from).inDays,
  _Unit.week => to.difference(from).inDays ~/ 7,
  _Unit.month => (to.year - from.year) * 12 + to.month - from.month,
  _Unit.year => to.year - from.year,
};

DateTime _at(DateTime from, int step, _Unit unit) => switch (unit) {
  _Unit.day => from.add(Duration(days: step)),
  _Unit.week => from.add(Duration(days: 7 * step)),
  _Unit.month => DateTime.utc(from.year, from.month + step),
  _Unit.year => DateTime.utc(from.year + step),
};

/// Folds sparse daily values into contiguous calendar slots, including silence.
/// A generated range is bounded even when an old library has malformed dates.
List<HistoryPlayStripBin> _group(
  List<HistoryPlayStripBin> daily,
  DateTime from,
  DateTime through,
  _Unit unit,
) {
  final n = _distance(from, through, unit) + 1;
  if (n < 1 || n > 1200) return const [];
  final totals = List.generate(n, (i) => _Totals());
  for (final day in daily) {
    final date = parseCalendarDateUtc(day.startDate);
    if (date == null || date.isBefore(from) || date.isAfter(through)) continue;
    totals[_distance(from, date, unit)].add(day);
  }
  return [
    for (int i = 0; i < n; i++)
      totals[i].bin(
        i,
        formatLocalDate(_at(from, i, unit)),
        formatLocalDate(
          _at(from, i + 1, unit).subtract(const Duration(days: 1)),
        ),
      ),
  ];
}

class _Totals {
  int plays = 0;
  int ms = 0;
  int done = 0;
  int skipped = 0;
  bool known = true;

  void add(HistoryPlayStripBin bin) {
    plays += bin.plays;
    ms += bin.listenedMs;
    done += bin.completedPlays ?? 0;
    skipped += bin.skippedPlays ?? 0;
    known &=
        bin.plays == 0 ||
        (bin.completedPlays != null && bin.skippedPlays != null);
  }

  HistoryPlayStripBin bin(int i, String from, String through) =>
      HistoryPlayStripBin(
        binIndex: i,
        startDate: from,
        endDate: through,
        plays: plays,
        listenedMs: ms,
        completedPlays: known ? done : null,
        skippedPlays: known ? skipped : null,
      );
}

// Older peers supply ranges spanning several dates. Never assign the entire
// interval to its first month or synthesize fractional daily play counts.
List<HistoryPlayStripBin> _summarize(List<HistoryPlayStripBin> ranges) {
  if (ranges.length <= 12) return ranges;
  final result = <HistoryPlayStripBin>[];
  for (int i = 0; i < 12; i++) {
    final start = (i * ranges.length) ~/ 12;
    final end = ((i + 1) * ranges.length) ~/ 12;
    final total = _Totals();
    for (int j = start; j < end; j++) {
      total.add(ranges[j]);
    }
    result.add(total.bin(i, ranges[start].startDate, ranges[end - 1].endDate));
  }
  return result;
}

typedef _Series = ({List<HistoryPlayStripBin> bins, _Unit? unit});

_Series _volume(
  BuildContext context,
  HistoryEntityFlyoutResponse report,
  HistoryPeriodScope scope,
) {
  final bins = report.playStrip;
  final daily = report.dailyPlays?.isNotEmpty == true
      ? report.dailyPlays!
      : bins;
  if (daily.isEmpty || daily.any((b) => b.startDate != b.endDate)) {
    return (bins: _summarize(bins), unit: null);
  }
  DateTime? start = parseCalendarDateUtc(
    bins.firstOrNull?.startDate ?? daily.first.startDate,
  );
  DateTime? end = parseCalendarDateUtc(
    bins.lastOrNull?.endDate ?? daily.last.endDate,
  );
  var unit = _Unit.day;
  switch (scope) {
    case HistoryPeriodScopeYear(:final year):
      start = DateTime.utc(year);
      end = DateTime.utc(year, 12, 31);
      unit = _Unit.month;
    case HistoryPeriodScopeMonth(:final year, :final month):
      start = DateTime.utc(year, month);
      end = DateTime.utc(year, month + 1, 0);
    case HistoryPeriodScopeWeek(:final isoWeekStart):
      start = parseCalendarDateUtc(isoWeekStart);
      end = start?.add(const Duration(days: 6));
    case HistoryPeriodScopeAll():
      final years = context.read<HistoryScopeProvider?>()?.jumpList?.years;
      if (years != null && years.isNotEmpty) {
        for (final entry in years) {
          if (start != null && entry.year < start.year) {
            start = DateTime.utc(entry.year);
          }
          if (end != null && entry.year > end.year) {
            end = DateTime.utc(entry.year, 12, 31);
          }
        }
      }
      unit = _Unit.year;
    default:
      if (start != null && end != null) {
        final length = end.difference(start).inDays + 1;
        unit = length <= 31
            ? _Unit.day
            : length <= 120
            ? _Unit.week
            : length <= 1096
            ? _Unit.month
            : _Unit.year;
      }
  }
  if (start != null && end != null) {
    final result = _group(daily, start, end, unit);
    if (result.isNotEmpty) return (bins: result, unit: unit);
  }
  return (bins: _summarize(bins), unit: null);
}

/// A calendar-aligned chart. A year always has twelve positions, including
/// future months and months where this particular artist was silent.
class HistoryEntityTrends extends StatelessWidget {
  const HistoryEntityTrends({
    super.key,
    required this.report,
    required this.scope,
    required this.onCalendar,
  });
  final HistoryEntityFlyoutResponse report;
  final HistoryPeriodScope scope;
  final ValueChanged<String> onCalendar;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final series = _volume(context, report, scope);
    final bins = series.bins;
    if (bins.isEmpty) return const SizedBox.shrink();
    final locale = verifiedHistoryDateLocale(context);
    final number = NumberFormat.decimalPattern(locale);
    final fullMonth = DateFormat.MMMM(locale);
    final shortDate = DateFormat.MMMd(locale);
    final shortDay = DateFormat.E(locale);
    final narrowMonth = fullMonth.dateSymbols.NARROWMONTHS;
    final items = <HistoryColumn>[];
    final peak = _peak(bins.map((e) => e.plays));
    var busiest = '';
    for (final (i, bin) in bins.indexed) {
      final date = parseCalendarDateUtc(bin.startDate);
      final (axis, title) = date == null
          ? (bin.startDate, bin.startDate)
          : switch (series.unit) {
              _Unit.month => (
                narrowMonth[date.month - 1],
                fullMonth.format(date),
              ),
              _Unit.year => ('${date.year}', '${date.year}'),
              _Unit.day when scope is HistoryPeriodScopeWeek => (
                shortDay.format(date),
                shortDay.format(date),
              ),
              _Unit.day => ('${date.day}', shortDate.format(date)),
              _Unit.week => (
                shortDate.format(date),
                s.historyEntityWeekOf(shortDate.format(date)),
              ),
              null => (
                shortDate.format(date),
                '${shortDate.format(date)} – ${historyDetailDate(context, bin.endDate, short: true)}',
              ),
            };
      if (peak == i) busiest = title;
      items.add((
        label: axis,
        value: bin.plays.toDouble(),
        description: [
          title,
          s.historyPlaysCount(bin.plays),
          historySpokenDuration(context, bin.listenedMs),
        ].join(', '),
      ));
    }
    final heading = s.historyEntityOver(_period(context, scope));
    return HistoryEntitySection(
      title: heading,
      claim: s.historyEntityMostPlays(
        busiest,
        number.format(bins[peak].plays),
        number.format(report.plays),
      ),
      child: _Chart(
        title: heading,
        items: items,
        peak: peak,
        height: 130,
        every: items.length > 16 ? 3 : 1,
        onSelected: series.unit == _Unit.day
            ? (i) => onCalendar(bins[i].startDate)
            : null,
      ),
    );
  }
}

/// Local listening hours and a comparison with the whole period's peak.
class HistoryEntityHours extends StatelessWidget {
  const HistoryEntityHours({super.key, required this.report});
  final HistoryEntityFlyoutResponse report;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final hours = report.hourlyPlays;
    final peak = _peak(hours);
    final all = report.overallPeakHour;
    final hour = formatHourLabel(peak);
    final diff = all == null ? 0 : (all - peak).abs();
    final distance = diff < 24 - diff ? diff : 24 - diff;
    final claim = all == null || all < 0 || all > 23
        ? s.historyEntityPeak(hour)
        : distance > 1
        ? s.historyEntityComparedPeak(hour, formatHourLabel(all))
        : s.historyEntitySamePeak(hour);
    return HistoryEntitySection(
      title: s.historyEntityWhen,
      claim: claim,
      child: _Chart(
        title: s.historyEntityWhen,
        height: 96,
        every: 6,
        peak: peak,
        items: [
          for (final (i, n) in hours.indexed)
            (
              label: '$i'.padLeft(2, '0'),
              value: n.toDouble(),
              description: '${formatHourLabel(i)}, ${s.historyPlaysCount(n)}',
            ),
        ],
      ),
    );
  }
}

/// The strip switches grain with the available width. Individual marks encode
/// the listened fraction, whereas stacked date groups encode outcome counts.
class HistoryEntityPlayStrip extends StatelessWidget {
  const HistoryEntityPlayStrip({
    super.key,
    required this.report,
    required this.onCalendar,
  });
  final HistoryEntityFlyoutResponse report;
  final ValueChanged<String> onCalendar;

  String _claim(BuildContext context) {
    final s = S.of(context);
    final number = NumberFormat.decimalPattern(
      verifiedHistoryDateLocale(context),
    );
    final last = report.lastPlayedDate;
    final time = report.lastPlayedTime;
    final max = report.maxSkipMs;
    final median = report.skipMedianMs;
    final date = last == null
        ? null
        : historyDetailDate(context, last, short: true);
    final seconds = median == null ? null : (median / 1000).round();
    return [
      s.historyEntityReachedEnd(
        number.format(report.completedPlays),
        s.historyPlaysCount(report.plays),
      ),
      if (report.skippedPlays > 0 && max != null && max < 60000)
        s.historyEntityEarlySkips
      else if (report.skippedPlays > 0 && seconds != null)
        s.historyEntityTypicalSkip(
          '${seconds ~/ 60}:${(seconds % 60).toString().padLeft(2, '0')}',
        ),
      if (date != null)
        s.historyEntityLastPlayed(
          time == null || time.isEmpty
              ? date
              : s.historyEntityDateTime(date, time),
        ),
    ].join(' ');
  }

  _Series _bins(int capacity) {
    final daily = report.dailyPlays;
    if (daily != null && daily.isNotEmpty) {
      final from = parseCalendarDateUtc(daily.first.startDate);
      final through = parseCalendarDateUtc(daily.last.endDate);
      if (from != null && through != null) {
        final unit = _Unit.values.firstWhere(
          (u) => _distance(from, through, u) < capacity,
          orElse: () => _Unit.year,
        );
        final bins = _group(daily, from, through, unit);
        if (bins.isNotEmpty) return (unit: unit, bins: bins);
      }
    }
    final bins = report.playStrip;
    final dates = bins.every((b) => b.startDate == b.endDate);
    return (unit: dates ? _Unit.day : null, bins: bins);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final plays = report.individualPlays;
    return HistoryEntitySection(
      title: s.historyPlayStrip,
      claim: _claim(context),
      child: LayoutBuilder(
        builder: (context, bounds) {
          final cap = math.max(1, ((bounds.maxWidth + 2) / 5).floor());
          final individual =
              plays.isNotEmpty &&
              (plays.length <= cap ||
                  (report.dailyPlays?.isNotEmpty != true &&
                      report.playStrip.isEmpty));
          final grouped = individual ? null : _bins(cap);
          final bins = grouped?.bins;
          final unit = grouped?.unit;
          if (!individual && (bins == null || bins.isEmpty)) {
            return const SizedBox.shrink();
          }
          final first =
              report.firstPlayedDate ??
              (individual ? plays.first.localDate : bins!.first.startDate);
          final last =
              report.lastPlayedDate ??
              (individual ? plays.last.localDate : bins!.last.endDate);
          final colors = _StripColors(m);
          final items = individual
              ? [for (final (i, play) in plays.indexed) _play(context, i, play)]
              : [for (final bin in bins!) _range(context, bin, unit)];
          final selection = individual || unit == _Unit.day;
          final note = individual
              ? s.historyEntityPlayNote
              : switch (unit) {
                  _Unit.day => s.historyEntityDayNote,
                  _Unit.week => s.historyEntityWeekNote,
                  _Unit.month => s.historyEntityMonthNote,
                  _Unit.year => s.historyEntityYearNote,
                  null => s.historyPlayBins,
                };
          // A lone play is a 36 px mark with a full-size tap target.
          final width = individual
              ? math.min(
                  bounds.maxWidth,
                  math.max(historyActionExtent, items.length * 38.0 - 2),
                )
              : bounds.maxWidth;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: width,
                child: _Chart(
                  title: s.historyPlayStrip,
                  items: items,
                  peak: 0,
                  height: 72,
                  every: 1,
                  strip: (
                    first: historyDetailDate(context, first, short: true),
                    last: historyDetailDate(context, last, short: true),
                    colors: colors,
                    bins: bins,
                    playColors: individual
                        ? [
                            for (final play in plays)
                              colors.forPlay(play.outcome),
                          ]
                        : null,
                  ),
                  onSelected: selection
                      ? (i) => onCalendar(
                          individual ? plays[i].localDate : bins![i].startDate,
                        )
                      : null,
                ),
              ),
              const SizedBox(height: 6),
              Text(note, style: m.type(12, color: m.muted)),
            ],
          );
        },
      ),
    );
  }

  HistoryColumn _play(BuildContext context, int i, HistoryEntityPlay play) {
    final fraction = play.durationMs > 0
        ? (play.listenedMs / play.durationMs).clamp(0.0, 1.0)
        : 1.0;
    final time = play.localMinute == null
        ? formatHourLabel(play.localHour)
        : '${play.localHour.toString().padLeft(2, '0')}:${play.localMinute.toString().padLeft(2, '0')}';
    return (
      label: '${i + 1}',
      value: fraction * 100,
      description: [
        historyDetailDate(context, play.localDate),
        time,
        if (play.title.isNotEmpty) play.title,
        historyOutcomeName(context, play.outcome),
        historySpokenDuration(context, play.listenedMs),
        if (play.durationMs > 0) '${(fraction * 100).round()}%',
      ].join(', '),
    );
  }

  HistoryColumn _range(
    BuildContext context,
    HistoryPlayStripBin bin,
    _Unit? unit,
  ) {
    final s = S.of(context);
    final date = parseCalendarDateUtc(bin.startDate);
    final locale = verifiedHistoryDateLocale(context);
    final start = historyDetailDate(context, bin.startDate);
    final title = switch (unit) {
      _Unit.day => start,
      _Unit.week => s.historyEntityWeekOf(start),
      _Unit.month when date != null => DateFormat.yMMMM(locale).format(date),
      _Unit.year when date != null => '${date.year}',
      _ => '$start – ${historyDetailDate(context, bin.endDate)}',
    };
    return (
      label: title,
      value: bin.plays.toDouble(),
      description: [
        title,
        s.historyPlaysCount(bin.plays),
        if (bin.completedPlays case final done?)
          s.historyCompletedRatio(done, bin.plays),
        if (bin.skippedPlays case final skipped? when skipped > 0)
          s.historySkippedCount(skipped),
        historySpokenDuration(context, bin.listenedMs),
      ].join(', '),
    );
  }
}

class _StripColors {
  _StripColors(HistoryMetro m)
    : done = m.secondary,
      partial = m.bar,
      skip = m.down;
  final Color done;
  final Color partial;
  final Color skip;

  Color forPlay(HistoryPlayOutcome outcome) => switch (outcome) {
    HistoryPlayOutcome.playedThrough => done,
    HistoryPlayOutcome.partial => partial,
    HistoryPlayOutcome.skipped => skip,
  };
}

typedef _Strip = ({
  String first,
  String last,
  _StripColors colors,
  List<HistoryPlayStripBin>? bins,
  List<Color>? playColors,
});

class _Chart extends StatelessWidget {
  const _Chart({
    required this.title,
    required this.items,
    required this.peak,
    required this.height,
    required this.every,
    this.strip,
    this.onSelected,
  });
  final String title;
  final List<HistoryColumn> items;
  final int peak;
  final double height;
  final int every;
  final _Strip? strip;
  final ValueChanged<int>? onSelected;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final scaler = MediaQuery.textScalerOf(context);
    final direction = Directionality.of(context);
    final individual = strip?.playColors != null;
    return HistoryColumns(
      items: items,
      label: title,
      selected: peak,
      onSelected: onSelected,
      height: height + math.max(0, scaler.scale(16) - 16),
      maximumValue: individual ? 100 : null,
      colors: strip?.playColors,
      formatValue: individual ? (v) => '${v.round()}%' : null,
      painter: (cursor) => _EntityChartPainter(
        items: items,
        peak: peak,
        cursor: cursor,
        every: every,
        strip: strip,
        m: m,
        scaler: scaler,
        direction: direction,
      ),
    );
  }
}

// Reuse HistoryColumns' single focus stop, pointer/touch inspection, and
// adjustable semantics. Only the marks and their precise axes differ here.
class _EntityChartPainter extends CustomPainter {
  const _EntityChartPainter({
    required this.items,
    required this.peak,
    required this.cursor,
    required this.every,
    required this.strip,
    required this.m,
    required this.scaler,
    required this.direction,
  });

  final List<HistoryColumn> items;
  final int peak;
  final int? cursor;
  final int every;
  final _Strip? strip;
  final HistoryMetro m;
  final TextScaler scaler;
  final TextDirection direction;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty || items.isEmpty) return;
    final n = items.length;
    final detail = strip;
    final gap = math.min(
      detail != null || n > 16 ? 2.0 : 4.0,
      size.width / n * .45,
    );
    final plotWidth = detail?.playColors != null && n == 1
        ? math.min(36.0, size.width)
        : size.width;
    final step = (plotWidth + gap) / n;
    final width = step - gap;
    final baseline =
        size.height -
        (detail == null ? 22 : 20) -
        math.max(0, scaler.scale(16) - 16);
    final height = baseline - (detail == null ? 22 : 0);
    final maximum = detail?.playColors != null
        ? 100.0
        : items.fold(1.0, (max, item) => math.max(max, item.value));
    final ink = Paint();
    double lastEdge = -1;
    for (final (i, item) in items.indexed) {
      final x = i * step;
      var bottom = baseline;
      void rect(double h, Color color) {
        if (h <= 0) return;
        bottom -= h;
        canvas.drawRect(Rect.fromLTWH(x, bottom, width, h), ink..color = color);
      }

      final active = cursor == i || peak == i;
      final h = item.value / maximum * height;
      if (detail == null) {
        if (item.value > 0) rect(math.max(2, h), active ? m.accent : m.bar);
        if (i % every == 0) {
          final edge = _label(
            canvas,
            item.label,
            x + width / 2,
            size.height - 5,
            size.width,
            after: lastEdge,
            active: active,
          );
          if (edge != null) lastEdge = edge + 4;
        }
      } else if (detail.playColors != null) {
        rect(math.max(3, h), detail.playColors![i]);
      } else {
        final bin = detail.bins![i];
        final done = bin.completedPlays;
        final skipped = bin.skippedPlays;
        if (done != null && skipped != null) {
          rect(height * done / maximum, detail.colors.done);
          rect(
            height * (bin.plays - done - skipped) / maximum,
            detail.colors.partial,
          );
          rect(height * skipped / maximum, detail.colors.skip);
        } else {
          rect(h, detail.colors.done);
        }
      }
      if (cursor == i) {
        canvas.drawRect(
          Rect.fromLTWH(x, 0, width, baseline),
          ink..color = m.ink.withValues(alpha: m.highContrast ? .36 : .14),
        );
      }
    }
    canvas.drawRect(
      Rect.fromLTWH(0, baseline, plotWidth, 1),
      ink..color = m.hairline,
    );
    if (detail != null) {
      final end = _label(canvas, detail.first, 0, size.height - 5, size.width);
      if (n > 1) {
        _label(
          canvas,
          detail.last,
          size.width,
          size.height - 5,
          size.width,
          after: (end ?? 0) + 4,
        );
      }
    }
  }

  double? _label(
    Canvas canvas,
    String label,
    double x,
    double y,
    double width, {
    double after = -1,
    bool active = false,
  }) {
    final text = TextPainter(
      text: TextSpan(
        text: label,
        style: m.type(
          12,
          color: active ? m.ink : m.muted,
          weight: active ? FontWeight.w600 : FontWeight.w400,
          height: 1,
          tabular: true,
        ),
      ),
      textDirection: direction,
      textScaler: scaler,
      maxLines: 1,
    )..layout();
    try {
      if (text.width > width) return null;
      final left = (x - text.width / 2).clamp(0.0, width - text.width);
      if (left < after) return null;
      text.paint(
        canvas,
        Offset(
          left,
          y - text.computeDistanceToActualBaseline(TextBaseline.alphabetic),
        ),
      );
      return left + text.width;
    } finally {
      text.dispose();
    }
  }

  @override
  bool shouldRepaint(_EntityChartPainter old) =>
      cursor != old.cursor ||
      peak != old.peak ||
      items != old.items ||
      strip != old.strip ||
      m.dark != old.m.dark ||
      m.accent != old.m.accent ||
      m.ink != old.m.ink ||
      m.highContrast != old.m.highContrast ||
      scaler != old.scaler ||
      direction != old.direction ||
      every != old.every;
}
