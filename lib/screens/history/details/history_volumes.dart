import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:intl/intl.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../utils/history/history_formatters.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../history_route_parameters.dart';

/// Inclusive date interval for local, date-only history records.
typedef HistoryRange = ({DateTime start, DateTime end});

/// The inclusive bounds used by the Rust history queries. All-time has no
/// bounds. Dates are UTC midnights so changing clocks never moves a column.
HistoryRange? currentHistoryRange(
  HistoryPeriodScope scope,
  String todayLocalDate,
) {
  final today = parseCalendarDateUtc(todayLocalDate);
  if (today == null) return null;
  switch (scope) {
    case HistoryPeriodScopeYear(:final year):
      return (
        start: DateTime.utc(year),
        end: year == today.year ? today : DateTime.utc(year, 12, 31),
      );
    case HistoryPeriodScopeMonth(:final year, :final month):
      return (
        start: DateTime.utc(year, month),
        end: year == today.year && month == today.month
            ? today
            : DateTime.utc(year, month + 1, 0),
      );
    case HistoryPeriodScopeWeek(:final isoWeekStart):
      final date = parseCalendarDateUtc(isoWeekStart);
      if (date == null) return null;
      final start = date.subtract(Duration(days: date.weekday - 1));
      final end = start.add(const Duration(days: 6));
      return (
        start: start,
        end: today.isBefore(start) || today.isAfter(end) ? end : today,
      );
    case HistoryPeriodScopeRollingDays(:final days):
      if (days > 3652059) return null;
      return (
        start: today.subtract(Duration(days: math.max(0, days - 1))),
        end: today,
      );
    case HistoryPeriodScopeCustom(:final startDate, :final endDate):
      final start = parseCalendarDateUtc(startDate);
      final end = parseCalendarDateUtc(endDate);
      if (start == null || end == null || end.isBefore(start)) return null;
      return (start: start, end: end);
    default:
      return null;
  }
}

/// Previous period through the same date, clamped to the previous month or
/// year's last day. Custom and rolling ranges compare equal-length spans.
HistoryPeriodScopeCustom? previousHistoryScope(
  HistoryPeriodScope scope,
  String todayLocalDate,
) {
  final range = currentHistoryRange(scope, todayLocalDate);
  if (range == null) return null;
  final first = range.start;
  final last = range.end;
  late final DateTime start;
  late final DateTime end;
  if (scope is HistoryPeriodScopeYear || scope is HistoryPeriodScopeMonth) {
    final yearly = scope is HistoryPeriodScopeYear;
    start = yearly
        ? DateTime.utc(first.year - 1)
        : DateTime.utc(first.year, first.month - 1);
    final month = yearly ? last.month : start.month;
    final endOfMonth = DateTime.utc(start.year, month + 1, 0);
    final ongoing = formatLocalDate(last) == todayLocalDate;
    end = ongoing && last.day < endOfMonth.day
        ? DateTime.utc(start.year, month, last.day)
        : endOfMonth;
  } else {
    final offset = Duration(
      days: scope is HistoryPeriodScopeWeek
          ? 7
          : last.difference(first).inDays + 1,
    );
    start = first.subtract(offset);
    end = last.subtract(offset);
  }
  if (start.year < 1) return null;
  return HistoryPeriodScopeCustom(
    startDate: formatLocalDate(start),
    endDate: formatLocalDate(end),
  );
}

/// A complete day, month, year or relative interval from the activity chart.
class HistoryVolumeBucket {
  HistoryVolumeBucket._(this.start, this.end);

  final DateTime start;
  final DateTime end;
  int _plays = 0;
  int _listenedMs = 0;

  int get plays => _plays;
  int get listenedMs => _listenedMs;

  /// Hours include fractional hours so short sessions stay visible.
  double value(bool byTime) =>
      byTime ? _listenedMs / Duration.millisecondsPerHour : _plays.toDouble();
}

/// Single-pass aggregation of sparse daily rollups. Unlike the day log,
/// columns include silent days. Unelapsed dates are excluded from the mean.
class HistoryVolumes {
  HistoryVolumes({
    required this.scope,
    required String todayLocalDate,
    required List<HistoryCalendarDayCell> days,
    List<HistoryCalendarDayCell>? previousDays,
  }) {
    _today = parseCalendarDateUtc(todayLocalDate);
    final range = currentHistoryRange(scope, todayLocalDate);
    final count = range == null
        ? 0
        : range.end.difference(range.start).inDays + 1;
    // For arbitrary ranges compare equal offsets, even across different
    // calendar months. Bound the number of columns on long custom ranges.
    final stride = count <= 31
        ? 1
        : count <= 168
        ? 7
        : (count / 24).ceil();
    buckets = _aggregate(range, days, stride);
    final prior = previousHistoryScope(scope, todayLocalDate);
    _previous = previousDays == null || prior == null
        ? null
        : _aggregate(
            currentHistoryRange(prior, todayLocalDate),
            previousDays,
            stride,
          );
  }

  final HistoryPeriodScope scope;
  late final DateTime? _today;
  late final List<HistoryVolumeBucket> buckets;
  late final List<HistoryVolumeBucket>? _previous;

  List<HistoryVolumeBucket> _aggregate(
    HistoryRange? range,
    List<HistoryCalendarDayCell> days,
    int stride,
  ) {
    final result = <HistoryVolumeBucket>[];
    if (scope is HistoryPeriodScopeAll) {
      final byYear = <int, HistoryVolumeBucket>{};
      for (final day in days) {
        final year = parseCalendarDateUtc(day.localDate)?.year;
        if (year == null) continue;
        final bucket = byYear.putIfAbsent(
          year,
          () => HistoryVolumeBucket._(
            DateTime.utc(year),
            DateTime.utc(year, 12, 31),
          ),
        );
        bucket._plays += day.plays;
        bucket._listenedMs += day.listenedMs;
      }
      return byYear.values.toList()..sort((a, b) => a.start.compareTo(b.start));
    }
    if (range == null) return result;
    final monthly = scope is HistoryPeriodScopeYear;
    final step = monthly ? 1 : stride;
    for (var start = range.start; !start.isAfter(range.end);) {
      final next = monthly
          ? DateTime.utc(start.year, start.month + 1)
          : start.add(Duration(days: step));
      final end = next.subtract(const Duration(days: 1));
      result.add(
        HistoryVolumeBucket._(start, end.isAfter(range.end) ? range.end : end),
      );
      start = next;
    }
    for (final day in days) {
      final date = parseCalendarDateUtc(day.localDate);
      if (date == null ||
          date.isBefore(range.start) ||
          date.isAfter(range.end)) {
        continue;
      }
      final index = monthly
          ? date.month - 1
          : date.difference(range.start).inDays ~/ step;
      result[index]._plays += day.plays;
      result[index]._listenedMs += day.listenedMs;
    }
    return result;
  }

  /// Column labels and complete descriptions for tooltips and speech.
  List<({String label, String description, double value})> items(
    BuildContext context, {
    bool byTime = false,
  }) {
    final locale = verifiedHistoryDateLocale(context);
    final short = switch (scope) {
      HistoryPeriodScopeAll() => DateFormat.y(locale),
      HistoryPeriodScopeYear() => DateFormat.MMM(locale),
      HistoryPeriodScopeMonth() => DateFormat.d(locale),
      HistoryPeriodScopeWeek() => DateFormat.E(locale),
      _ => DateFormat.Md(locale),
    };
    final long = switch (scope) {
      HistoryPeriodScopeAll() => DateFormat.y(locale),
      HistoryPeriodScopeYear() => DateFormat.yMMMM(locale),
      _ => DateFormat.yMMMEd(locale),
    };
    final s = S.of(context);
    String description(HistoryVolumeBucket b) {
      final span =
          b.start != b.end &&
          scope is! HistoryPeriodScopeYear &&
          scope is! HistoryPeriodScopeAll;
      final endDate = span ? ' – ${long.format(b.end)}' : '';
      return '${long.format(b.start)}$endDate · ${s.historyPlaysCount(b.plays)} · ${historySpokenDuration(context, b.listenedMs)}';
    }

    return [
      for (var i = 0; i < buckets.length; i++)
        (
          label: short.format(buckets[i].start),
          description: [
            description(buckets[i]),
            if (i < (_previous?.length ?? 0)) description(_previous![i]),
          ].join('\n'),
          value: buckets[i].value(byTime),
        ),
    ];
  }

  /// Values for comparison ticks, aligned by index within the period.
  List<double>? previousValues({bool byTime = false}) =>
      _previous?.map((b) => b.value(byTime)).toList(growable: false);

  /// Mean height of elapsed columns, including silent intervals.
  double average({bool byTime = false}) {
    final today = _today;
    final elapsed = today == null
        ? buckets
        : buckets.where((b) => !b.start.isAfter(today)).toList();
    return elapsed.isEmpty
        ? 0
        : elapsed.fold<double>(0, (sum, b) => sum + b.value(byTime)) /
              elapsed.length;
  }

  /// Drill down to the pressed year or month, or inspect a single day's log.
  void open(BuildContext context, int index) {
    if (index < 0 || index >= buckets.length) return;
    final bucket = buckets[index];
    final date = bucket.start;
    final provider = context.read<HistoryScopeProvider>();
    if (scope is HistoryPeriodScopeAll) {
      provider.setScope(HistoryPeriodScopeYear(year: date.year));
    } else if (scope is HistoryPeriodScopeYear) {
      provider.setScope(
        HistoryPeriodScopeMonth(year: date.year, month: date.month),
      );
    } else if (bucket.start != bucket.end) {
      provider.setScope(
        HistoryPeriodScopeCustom(
          startDate: formatLocalDate(date),
          endDate: formatLocalDate(bucket.end),
        ),
      );
    } else {
      $push(
        historyCalendarRoute,
        arguments: HistoryCalendarParameter(
          selectedDate: formatLocalDate(date),
        ),
      );
    }
  }
}
