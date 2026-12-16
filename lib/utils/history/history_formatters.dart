import 'package:flutter/widgets.dart';
import 'package:intl/intl.dart';

import '../../bindings/bindings.dart';
import '../l10n.dart';

/// Formats a local [DateTime] as `YYYY-MM-DD`.
String formatLocalDate(DateTime date) {
  final year = date.year.toString().padLeft(4, '0');
  final month = date.month.toString().padLeft(2, '0');
  final day = date.day.toString().padLeft(2, '0');
  return '$year-$month-$day';
}

/// Formats the Monday of the ISO week containing [date] as `YYYY-MM-DD`.
String formatIsoWeekStart(DateTime date) {
  final offsetFromMonday = date.weekday - DateTime.monday;
  final monday = DateTime(date.year, date.month, date.day - offsetFromMonday);
  return formatLocalDate(monday);
}

/// Parses a `YYYY-MM-DD` local calendar date into a UTC [DateTime] at midnight
/// so calendar-day arithmetic is immune to local DST transitions.
DateTime? parseCalendarDateUtc(String? date) {
  if (date == null || date.length < 10) return null;
  if (date[4] != '-' || date[7] != '-') return null;
  final year = int.tryParse(date.substring(0, 4));
  final month = int.tryParse(date.substring(5, 7));
  final day = int.tryParse(date.substring(8, 10));
  if (year == null ||
      month == null ||
      day == null ||
      year < 1 ||
      year > 9999 ||
      month < 1 ||
      month > 12 ||
      day < 1 ||
      day > 31) {
    return null;
  }
  final utc = DateTime.utc(year, month, day);
  if (utc.year != year || utc.month != month || utc.day != day) return null;
  return utc;
}

/// Returns whether [localDate] (`YYYY-MM-DD`) falls within the 7-day ISO week
/// starting at [isoWeekStart] (`YYYY-MM-DD`), comparing UTC calendar dates so
/// DST transitions never skew day counts.
bool isDateInIsoWeekUtc(String localDate, String isoWeekStart) {
  final start = parseCalendarDateUtc(isoWeekStart);
  final date = parseCalendarDateUtc(localDate);
  if (start == null || date == null) return false;
  final diffDays = date.difference(start).inDays;
  return diffDays >= 0 && diffDays < 7;
}

/// Returns whether opening [localDate] in Calendar requires switching [scope]
/// to [HistoryPeriodScopeYear] for that day's year.
bool shouldSwitchCalendarScopeForDate(
  HistoryPeriodScope scope,
  String localDate, {
  required String todayLocalDate,
}) {
  final dateUtc = parseCalendarDateUtc(localDate);
  if (dateUtc == null) return false;

  return switch (scope) {
    HistoryPeriodScopeAll() => false,
    HistoryPeriodScopeYear(:final year) => year != dateUtc.year,
    HistoryPeriodScopeMonth(:final year, :final month) =>
      year != dateUtc.year || month != dateUtc.month,
    HistoryPeriodScopeWeek(:final isoWeekStart) =>
      !isDateInIsoWeekUtc(localDate, isoWeekStart),
    HistoryPeriodScopeRollingDays(:final days) => () {
      final todayUtc = parseCalendarDateUtc(todayLocalDate);
      if (todayUtc == null || days <= 0) return true;
      final startUtc = todayUtc.subtract(Duration(days: days - 1));
      return dateUtc.isBefore(startUtc) || dateUtc.isAfter(todayUtc);
    }(),
    HistoryPeriodScopeCustom(:final startDate, :final endDate) => () {
      final startUtc = parseCalendarDateUtc(startDate);
      final endUtc = parseCalendarDateUtc(endDate);
      if (startUtc == null || endUtc == null) return true;
      return dateUtc.isBefore(startUtc) || dateUtc.isAfter(endUtc);
    }(),
    _ => true,
  };
}

/// Resolves an `intl`-verified locale tag for [DateFormat] from [context],
/// safely mapping custom Rune locales to supported ICU locales.
String verifiedHistoryDateLocale(BuildContext context) {
  final locale = Localizations.localeOf(context);
  final tag = locale.toLanguageTag();
  if (DateFormat.localeExists(tag)) {
    return tag;
  }
  if (locale.languageCode == 'zh') {
    if (locale.scriptCode == 'Hant' && DateFormat.localeExists('zh_TW')) {
      return 'zh_TW';
    }
    if (locale.scriptCode == 'Hans' && DateFormat.localeExists('zh_CN')) {
      return 'zh_CN';
    }
  }
  return Intl.verifiedLocale(
        locale.languageCode,
        DateFormat.localeExists,
        onFailure: (_) => 'en',
      ) ??
      'en';
}

/// Formats [scope] into a concise localized label for the History header and
/// period selector controls.
String formatHistoryPeriodScope(
  BuildContext context,
  HistoryPeriodScope scope,
) {
  final s = S.of(context);
  final localeTag = verifiedHistoryDateLocale(context);

  return switch (scope) {
    HistoryPeriodScopeYear(:final year) => '$year',
    HistoryPeriodScopeMonth(:final year, :final month) =>
      DateFormat.yMMM(localeTag).format(DateTime(year, month)),
    HistoryPeriodScopeWeek() => s.historyThisWeek,
    HistoryPeriodScopeAll() => s.historyAllTime,
    HistoryPeriodScopeRollingDays(:final days) => s.historyLastDays(days),
    HistoryPeriodScopeCustom(:final startDate, :final endDate) =>
      '$startDate – $endDate',
    _ => s.historyAllTime,
  };
}

/// Formats a millisecond duration into a compact human-readable string.
String formatDurationMs(int ms) {
  if (ms <= 0) return '0s';
  if (ms < 1000) return '<1s';

  final totalSeconds = ms ~/ 1000;
  if (totalSeconds < 60) {
    return '${totalSeconds}s';
  }

  final totalMinutes = totalSeconds ~/ 60;
  final seconds = totalSeconds % 60;
  if (totalMinutes < 60) {
    return seconds > 0 ? '${totalMinutes}m ${seconds}s' : '${totalMinutes}m';
  }

  final hours = totalMinutes ~/ 60;
  final minutes = totalMinutes % 60;
  return minutes > 0 ? '${hours}h ${minutes}m' : '${hours}h';
}

/// Formats an RFC3339 timestamp string into local `HH:mm`, falling back to
/// [rfc3339] if unparseable.
String formatLocalTime(String rfc3339) {
  final parsed = DateTime.tryParse(rfc3339)?.toLocal();
  if (parsed == null) return rfc3339;
  final hour = parsed.hour.toString().padLeft(2, '0');
  final minute = parsed.minute.toString().padLeft(2, '0');
  return '$hour:$minute';
}

/// Formats a percentage on the 0..100 scale to one decimal place.
String formatPercent(double pct) {
  if (!pct.isFinite || pct.abs() < 0.05) return '0.0%';
  return '${pct.toStringAsFixed(1)}%';
}

/// Formats an optional percentage delta on the 0..100 scale with an explicit
/// sign, or an em dash when unavailable.
String formatDeltaPct(double? pct) {
  if (pct == null || !pct.isFinite) return '\u2014';
  if (pct.abs() < 0.05) return '0.0%';
  if (pct > 0) return '+${pct.toStringAsFixed(1)}%';
  return '${pct.toStringAsFixed(1)}%';
}

/// Formats a chart rank change or marks brand-new entries.
String formatRankDelta(
  int? delta,
  bool isNewEver, {
  String newLabel = 'New',
}) {
  if (isNewEver) return newLabel;
  if (delta == null) return '\u2014';
  if (delta > 0) return '+$delta';
  if (delta < 0) return '$delta';
  return '=';
}

/// Formats an hour in 0..23 as `HH:00`.
String formatHourLabel(int hour) {
  final clamped = hour.clamp(0, 23);
  return '${clamped.toString().padLeft(2, '0')}:00';
}

/// Formats a 0-based Monday-first weekday index (`0` = Mon .. `6` = Sun).
String formatWeekdayLabel(int dow) {
  const names = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
  if (dow < 0 || dow >= names.length) return 'Day $dow';
  return names[dow];
}

/// Formats [HistoryPlaySourceContext] into a concise English label.
String formatPlaySourceContext(HistoryPlaySourceContext sourceContext) {
  return switch (sourceContext) {
    HistoryPlaySourceContext.album => 'Album',
    HistoryPlaySourceContext.playlist => 'Playlist',
    HistoryPlaySourceContext.mix => 'Mix',
    HistoryPlaySourceContext.cosmos => 'Cosmos',
    HistoryPlaySourceContext.search => 'Search',
    HistoryPlaySourceContext.queue => 'Queue',
    HistoryPlaySourceContext.unknown => 'Unknown',
  };
}

/// Formats [HistoryPlayOutcome] into a concise English label.
String formatPlayOutcome(HistoryPlayOutcome outcome) {
  return switch (outcome) {
    HistoryPlayOutcome.playedThrough => 'Completed',
    HistoryPlayOutcome.partial => 'Partial',
    HistoryPlayOutcome.skipped => 'Skipped',
  };
}
