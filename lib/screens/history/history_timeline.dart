import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/router_path.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import 'history_route_parameters.dart';
import 'widgets/history_raw_widgets.dart';
import 'widgets/history_scoped_loader.dart';

export '../../utils/history/history_formatters.dart'
    show
        parseCalendarDateUtc,
        isDateInIsoWeekUtc,
        shouldSwitchCalendarScopeForDate;

class HistoryTimelinePage extends StatefulWidget {
  const HistoryTimelinePage({super.key});

  @override
  State<HistoryTimelinePage> createState() => _HistoryTimelinePageState();
}

class _HistoryTimelinePageState extends State<HistoryTimelinePage>
    with
        HistoryScopedLoaderMixin<
          HistoryTimelinePage,
          HistoryTimelineResponse
        > {
  bool _hasInitializedRoute = false;
  int? _lastLibraryGeneration;
  int? _selectedYear;
  String? _focusDate;

  @override
  bool get reloadsOnScopeChange => false;

  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyTimelineRequest;

  @override
  void didChangeDependencies() {
    if (ModalRoute.of(context)?.isCurrent == false) {
      super.didChangeDependencies();
      return;
    }

    final libraryGeneration =
        context.read<HistoryScopeProvider>().libraryGeneration;
    if (!_hasInitializedRoute) {
      _hasInitializedRoute = true;
      final rawArgs =
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter;
      final param = extractHistoryRouteParameter<HistoryTimelineParameter>(
        rawArgs,
      );
      _focusDate = param?.focusDate;
      _selectedYear = param?.year ?? parseCalendarDateUtc(_focusDate)?.year;
    } else if (_lastLibraryGeneration != null &&
        _lastLibraryGeneration != libraryGeneration) {
      _selectedYear = null;
      _focusDate = null;
    }
    _lastLibraryGeneration = libraryGeneration;

    super.didChangeDependencies();
  }

  @override
  Future<HistoryTimelineResponse> loadHistoryData(HistoryPeriodScope scope) =>
      fetchHistoryTimeline(year: _selectedYear);

  @override
  void onDataLoaded(HistoryTimelineResponse response) {
    _selectedYear = response.year > 0 ? response.year : null;
  }

  void _openDayInCalendar(String localDate) {
    final dayYear = parseCalendarDateUtc(localDate)?.year;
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

  void _selectYear(int year) {
    if (!isRequestAvailable) return;
    if (_selectedYear == year && data?.year == year) return;
    _selectedYear = year;
    retryHistoryLoad();
  }

  Widget _buildYearsPane(BuildContext context, bool isHorizontal) {
    final response = data;

    return HistoryStageSection(
      title: 'Years',
      child: HistoryRawPane(
        width: isHorizontal ? 240.0 : null,
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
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
    final response = data;

    return HistoryStageSection(
      title: 'Days',
      child: HistoryRawPane(
        width: isHorizontal ? 420.0 : null,
        spacing: 12.0,
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(
              error: loadError,
              onRetry: retryHistoryLoad,
            )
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
