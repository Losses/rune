import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/router_path.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/section/section_container.dart';
import 'history_route_parameters.dart';
import 'widgets/history_raw_widgets.dart';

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

class HistoryTimelinePage extends StatefulWidget {
  const HistoryTimelinePage({super.key});

  @override
  State<HistoryTimelinePage> createState() => _HistoryTimelinePageState();
}

class _HistoryTimelinePageState extends State<HistoryTimelinePage> {
  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  bool _hasInitialized = false;
  int? _selectedYear;
  String? _focusDate;
  int _requestGeneration = 0;

  HistoryTimelineResponse? _response;
  bool _isLoading = true;
  Object? _error;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scopeProvider = context.watch<HistoryScopeProvider>();
    final available = libraryRequestAvailable(
      context,
      (p) => p.historyTimelineRequest,
      listen: true,
    );
    final libraryChanged =
        _hasInitialized &&
        _activeLibraryGeneration != scopeProvider.libraryGeneration;
    final availabilityChanged = _hasInitialized && _isAvailable != available;

    if (!_hasInitialized) {
      final rawArgs =
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter;
      final param = extractHistoryRouteParameter<HistoryTimelineParameter>(
        rawArgs,
      );
      _focusDate = param?.focusDate;
      _selectedYear = param?.year ?? _parseYearFromDate(_focusDate);
    } else if (libraryChanged) {
      _selectedYear = null;
      _focusDate = null;
    }

    if (!_hasInitialized || libraryChanged || availabilityChanged) {
      _hasInitialized = true;
      _activeLibraryGeneration = scopeProvider.libraryGeneration;
      _isAvailable = available;

      if (!available) {
        _requestGeneration++;
        _response = null;
        _isLoading = false;
        _error = null;
      } else {
        unawaited(_loadTimeline(year: _selectedYear));
      }
    }
  }

  int? _parseYearFromDate(String? date) {
    if (date == null || date.length < 4) return null;
    final parsed = int.tryParse(date.substring(0, 4));
    if (parsed == null || parsed < 1 || parsed > 9999) return null;
    return parsed;
  }

  void _openDayInCalendar(String localDate) {
    final dayYear = _parseYearFromDate(localDate);
    if (dayYear != null) {
      final scopeProvider = context.read<HistoryScopeProvider>();
      if (shouldSwitchCalendarScopeForDate(
        scopeProvider.scope,
        localDate,
        todayLocalDate: scopeProvider.todayLocalDate,
      )) {
        scopeProvider.setScope(HistoryPeriodScopeYear(year: dayYear));
      }
    }
    $push(
      historyCalendarRoute,
      arguments: HistoryCalendarParameter(selectedDate: localDate),
    );
  }

  Future<void> _loadTimeline({int? year}) async {
    final generation = ++_requestGeneration;
    setState(() {
      _response = null;
      _isLoading = true;
      _error = null;
    });

    try {
      final response = await fetchHistoryTimeline(year: year);
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _response = response;
        _selectedYear = response.year > 0 ? response.year : null;
        _isLoading = false;
        _error = null;
      });
    } catch (error) {
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _response = null;
        _isLoading = false;
        _error = error;
      });
    }
  }

  void _selectYear(int year) {
    if (!_isAvailable) return;
    if (_selectedYear == year && _response?.year == year) return;
    _selectedYear = year;
    unawaited(_loadTimeline(year: year));
  }

  void _retry() {
    if (!_isAvailable) return;
    unawaited(_loadTimeline(year: _selectedYear));
  }

  SectionTitleOrientation _orientation(bool isHorizontal) => isHorizontal
      ? SectionTitleOrientation.vertical
      : SectionTitleOrientation.horizontal;

  EdgeInsets? _sectionPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(bottom: 24.0);

  EdgeInsets? _sectionChildPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(top: 32.0);

  Widget _buildYearsPane(BuildContext context, bool isHorizontal) {
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final response = _response;

    return SectionContainer(
      title: 'Years',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        width: isHorizontal ? 240.0 : null,
        children: [
          if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
          else if (response == null || response.availableYears.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No listening history years available',
            )
          else
            for (final year in response.availableYears)
              HistoryRawInteractiveRow(
                title: '$year',
                trailing: year == response.year ? 'Selected' : null,
                isSelected: year == response.year,
                onTap: () => _selectYear(year),
              ),
        ],
      ),
    );
  }

  Widget _buildDayCard(
    BuildContext context,
    HistoryTimelineDayEntry day,
    bool isFocused,
  ) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final typography = theme.typography;
    final secondaryColor = theme.resources.textFillColorSecondary;
    final hasAlbumKey =
        day.topAlbumUuid != null && day.topAlbumUuid!.isNotEmpty;
    final hasTrackKey = day.topTrackKey != null && day.topTrackKey!.isNotEmpty;
    final hasAlbumTitle =
        day.topAlbumTitle != null && day.topAlbumTitle!.isNotEmpty;
    final hasTrackTitle =
        day.topTrackTitle != null && day.topTrackTitle!.isNotEmpty;

    final content = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        HistoryRawInteractiveRow(
          title: day.localDate,
          subtitle:
              '${s.historyPlaysCount(day.plays)} · ${formatDurationMs(day.listenedMs)} · ${s.historyOpenInCalendar}',
          trailing: isFocused ? 'Focused' : null,
          isSelected: isFocused,
          onTap: () => _openDayInCalendar(day.localDate),
        ),
        if (hasAlbumKey) ...[
          const SizedBox(height: 4),
          HistoryRawInteractiveRow(
            title: hasAlbumTitle ? day.topAlbumTitle! : day.topAlbumUuid!,
            subtitle: 'Top album',
            onTap: () => $push(
              historyEntityRoute,
              arguments: HistoryEntityParameter(
                kind: HistoryEntityKindSignal.album,
                key: day.topAlbumUuid!,
                displayName:
                    hasAlbumTitle ? day.topAlbumTitle! : day.topAlbumUuid!,
              ),
            ),
          ),
        ] else if (hasAlbumTitle) ...[
          const SizedBox(height: 2),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10),
            child: Text(
              'Top album: ${day.topAlbumTitle}',
              style: typography.caption?.copyWith(color: secondaryColor),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
          ),
        ],
        if (hasTrackKey) ...[
          const SizedBox(height: 4),
          HistoryRawInteractiveRow(
            title: hasTrackTitle ? day.topTrackTitle! : day.topTrackKey!,
            subtitle: day.topTrackArtist != null &&
                    day.topTrackArtist!.isNotEmpty
                ? 'Top track · ${day.topTrackArtist}'
                : 'Top track',
            onTap: () => $push(
              historyEntityRoute,
              arguments: HistoryEntityParameter(
                kind: HistoryEntityKindSignal.track,
                key: day.topTrackKey!,
                displayName:
                    hasTrackTitle ? day.topTrackTitle! : day.topTrackKey!,
                contextNote: day.topTrackArtist,
              ),
            ),
          ),
        ] else if (hasTrackTitle) ...[
          const SizedBox(height: 2),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10),
            child: Text(
              day.topTrackArtist != null && day.topTrackArtist!.isNotEmpty
                  ? 'Top track: ${day.topTrackTitle} — ${day.topTrackArtist}'
                  : 'Top track: ${day.topTrackTitle}',
              style: typography.caption?.copyWith(color: secondaryColor),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
          ),
        ],
      ],
    );

    if (!isFocused) return content;

    return Container(
      padding: const EdgeInsets.all(6),
      decoration: BoxDecoration(
        border: Border.all(color: theme.accentColor, width: 1.5),
        borderRadius: BorderRadius.circular(6),
      ),
      child: content,
    );
  }

  Widget _buildDaysPane(BuildContext context, bool isHorizontal) {
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final response = _response;

    return SectionContainer(
      title: 'Days',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        width: isHorizontal ? 420.0 : null,
        spacing: 12.0,
        children: [
          if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
          else if (response == null || response.days.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No listening days recorded for this year',
            )
          else
            for (final day in response.days)
              _buildDayCard(context, day, day.localDate == _focusDate),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return HistoryStageScrollView(
      showCompactPeriodButton: false,
      builder: (context, isHorizontal) => [
        _buildYearsPane(context, isHorizontal),
        _buildDaysPane(context, isHorizontal),
      ],
    );
  }
}
