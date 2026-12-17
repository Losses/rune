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
    HistoryPeriodScopeWeek(:final isoWeekStart) => !isDateInIsoWeekUtc(
      localDate,
      isoWeekStart,
    ),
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
    HistoryPeriodScopeMonth(:final year, :final month) => DateFormat.yMMM(
      localeTag,
    ).format(DateTime(year, month)),
    HistoryPeriodScopeWeek() => s.historyThisWeek,
    HistoryPeriodScopeAll() => s.historyAllTime,
    HistoryPeriodScopeRollingDays(:final days) => s.historyLastDays(days),
    HistoryPeriodScopeCustom(:final startDate, :final endDate) =>
      '$startDate – $endDate',
    _ => s.historyAllTime,
  };
}

/// Compact localized duration for history figures, tooltips and speech.
String historyDuration(BuildContext context, int ms) {
  final s = S.of(context);
  return _compactDuration(
    ms,
    s.historyHoursShort,
    s.historyMinutesShort,
    s.historySecondsShort,
  );
}

int _roundedMinutes(int ms) =>
    ms <= 0 ? 0 : ms ~/ 60000 + (ms % 60000 >= 30000 ? 1 : 0);

/// Spoken equivalent of [historyHours], with the same rounding and full units.
String historySpokenHours(BuildContext context, int ms) =>
    _spokenMinutes(context, _roundedMinutes(ms));

String _spokenMinutes(BuildContext context, int total) {
  final strings = S.of(context);
  final hours = total ~/ 60;
  final minutes = total % 60;
  return [
    if (hours > 0) strings.historyWholeHours(hours),
    if (minutes > 0 || hours == 0) strings.historyWholeMinutes(minutes),
  ].join(' ');
}

/// Read out exactly the hours and minutes or minutes and seconds shown by
/// [historyDuration], including subsecond partial listens.
String historySpokenDuration(BuildContext context, int ms) {
  final s = S.of(context);
  if (ms <= 0) return s.historyWholeSeconds(0);
  if (ms < 1000) return s.historySubsecond;
  final minutes = ms ~/ 60000;
  if (minutes >= 60) return _spokenMinutes(context, minutes);
  final seconds = ms ~/ 1000 % 60;
  return [
    if (minutes > 0) s.historyWholeMinutes(minutes),
    if (seconds > 0) s.historyWholeSeconds(seconds),
  ].join(' ');
}

/// The panorama's numeric clock. Round once so a value that crosses an
/// hour boundary never ends in “60”. Use [historySpokenHours] for speech.
String historyHours(BuildContext context, int ms, {bool compact = false}) {
  final strings = S.of(context);
  final minutes = _roundedMinutes(ms);
  final hours = minutes ~/ 60;
  if (compact) {
    final remainder = minutes % 60;
    return [
      if (hours > 0) '$hours${strings.historyHoursShort}',
      if (remainder > 0 || hours == 0)
        '$remainder${strings.historyMinutesShort}',
    ].join(' ');
  }
  if (hours == 0) {
    final unit = strings.historyMinutesShort;
    return "$minutes ${unit == 'm' ? 'min' : unit}";
  }
  final amount = NumberFormat.decimalPattern(
    Localizations.localeOf(context).toString(),
  ).format(hours);
  final part = (minutes % 60).toString().padLeft(2, '0');
  return '$amount ${strings.historyHoursShort} $part';
}

/// Formats a duration without requiring a Flutter localization context.
String formatDurationMs(int ms) => _compactDuration(ms, 'h', 'm', 's');

String _compactDuration(int ms, String h, String m, String s) {
  if (ms <= 0) return '0$s';
  if (ms < 1000) return '<1$s';

  final totalSeconds = ms ~/ 1000;
  if (totalSeconds < 60) {
    return '$totalSeconds$s';
  }

  final totalMinutes = totalSeconds ~/ 60;
  final seconds = totalSeconds % 60;
  if (totalMinutes < 60) {
    return seconds > 0 ? '$totalMinutes$m $seconds$s' : '$totalMinutes$m';
  }

  final hours = totalMinutes ~/ 60;
  final minutes = totalMinutes % 60;
  return minutes > 0 ? '$hours$h $minutes$m' : '$hours$h';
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

/// Recorded local time for a calendar event or session. The Rust history
/// query attaches the offset in effect when the track played. Converting to
/// the current device timezone here would move plays across calendar days.
String historyRecordedTime(String rfc3339) {
  if (rfc3339.length >= 16 &&
      rfc3339[10] == 'T' &&
      rfc3339[13] == ':' &&
      DateTime.tryParse(rfc3339) != null) {
    return rfc3339.substring(11, 16);
  }
  return formatLocalTime(rfc3339);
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
String formatRankDelta(int? delta, bool isNewEver, {String newLabel = 'New'}) {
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
