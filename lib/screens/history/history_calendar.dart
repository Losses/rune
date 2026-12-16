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

class HistoryCalendarPage extends StatefulWidget {
  const HistoryCalendarPage({super.key});

  @override
  State<HistoryCalendarPage> createState() => _HistoryCalendarPageState();
}

class _HistoryCalendarPageState extends State<HistoryCalendarPage>
    with HistoryScopedLoaderMixin<HistoryCalendarPage, HistoryCalendarPayload> {
  String? _explicitSelectedDate;
  String? _loadedSelectedDate;
  bool _hasParsedRouteArgs = false;

  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyDeepPageRequest;

  @override
  void didChangeDependencies() {
    if (ModalRoute.of(context)?.isCurrent == false) {
      super.didChangeDependencies();
      return;
    }

    final scopeProvider = context.read<HistoryScopeProvider>();
    final prevScope = activeScope;
    final prevLibrary = activeLibraryGeneration;
    final prevAvailable = isRequestAvailable;

    if (!_hasParsedRouteArgs) {
      _hasParsedRouteArgs = true;
      final rawArgs =
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter;
      final param = extractHistoryRouteParameter<HistoryCalendarParameter>(
        rawArgs,
      );
      if (param?.selectedDate != null && param!.selectedDate!.isNotEmpty) {
        _explicitSelectedDate = param.selectedDate;
      }
    } else if (prevScope != scopeProvider.scope ||
        prevLibrary != scopeProvider.libraryGeneration) {
      _explicitSelectedDate = null;
    }

    final targetDate =
        _explicitSelectedDate ?? scopeProvider.selectedCalendarDate;
    final willMixinReload =
        prevScope == null ||
        prevScope != scopeProvider.scope ||
        prevLibrary != scopeProvider.libraryGeneration;
    final dateChanged = !willMixinReload && _loadedSelectedDate != targetDate;
    _loadedSelectedDate = targetDate;

    super.didChangeDependencies();

    if (dateChanged && isRequestAvailable && prevAvailable) {
      reloadHistoryData(notify: false);
    }
  }

  @override
  Future<HistoryCalendarPayload> loadHistoryData(
    HistoryPeriodScope scope,
  ) async {
    final scopeProvider = context.read<HistoryScopeProvider>();
    final response = await fetchHistoryDeepPage(
      scope,
      HistoryDeepPageKindCalendar(selectedDate: _loadedSelectedDate),
      todayLocalDate: scopeProvider.todayLocalDate,
    );
    final payload = response.payload;
    if (payload is HistoryDeepPagePayloadCalendar) {
      return payload.value;
    }
    throw StateError('Unexpected deep-page payload for Calendar');
  }

  void _selectDate(String localDate) {
    final scopeProvider = context.read<HistoryScopeProvider>();
    if (_explicitSelectedDate == localDate &&
        _loadedSelectedDate == localDate) {
      return;
    }
    _explicitSelectedDate = localDate;
    if (scopeProvider.selectedCalendarDate != localDate) {
      scopeProvider.setSelectedCalendarDate(localDate);
    } else {
      _loadedSelectedDate = localDate;
      retryHistoryLoad();
    }
  }

  Widget _buildDaysPane(BuildContext context) {
    final s = S.of(context);
    final typography = FluentTheme.of(context).typography;
    final payload = data;
    final activeDays =
        payload?.days.where((day) => day.plays > 0).toList().reversed.toList() ??
        const <HistoryCalendarDayCell>[];

    return HistoryStageSection(
      title: 'Days',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null)
            const HistoryRawStateBanner(isEmpty: true)
          else ...[
            HistoryRawMetricRow(
              label: 'Active days',
              value: '${payload.activeDays}',
            ),
            HistoryRawMetricRow(
              label: 'Longest streak',
              value: s.historyDaysCount(payload.longestStreak),
            ),
            HistoryRawMetricRow(
              label: 'Longest gap',
              value: s.historyDaysCount(payload.bestGapDays),
              detail: payload.gapEndDate != null
                  ? 'Ended ${payload.gapEndDate}'
                  : null,
            ),
            if (activeDays.isEmpty)
              const HistoryRawStateBanner(
                isEmpty: true,
                emptyMessage: 'No active dates in this period',
              )
            else ...[
              const SizedBox(height: 4),
              Text('Active dates', style: typography.bodyStrong),
              for (final cell in activeDays)
                HistoryRawInteractiveRow(
                  title: cell.localDate,
                  subtitle:
                      '${s.historyPlaysCount(cell.plays)} · ${formatDurationMs(cell.listenedMs)}',
                  trailing:
                      cell.localDate == payload.selectedDay?.localDate
                          ? 'Selected'
                          : 'Q${cell.quantile}',
                  isSelected: cell.localDate == payload.selectedDay?.localDate,
                  onTap: () => _selectDate(cell.localDate),
                ),
            ],
          ],
        ],
      ),
    );
  }

  Widget _buildSelectedDayPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final typography = FluentTheme.of(context).typography;
    final payload = data;
    final selectedDay = payload?.selectedDay;

    return HistoryStageSection(
      title: 'Selected day',
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (selectedDay == null)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'Select a date to inspect its listening log',
            )
          else ...[
            HistoryRawMetricRow(
              label: 'Date',
              value: selectedDay.localDate,
            ),
            HistoryRawMetricRow(
              label: 'Plays',
              value: '${selectedDay.plays}',
            ),
            HistoryRawMetricRow(
              label: 'Listened time',
              value: formatDurationMs(selectedDay.listenedMs),
            ),
            HistoryRawInteractiveRow(
              title: s.historyOpenInTimeline,
              subtitle: 'Jump to ${selectedDay.localDate} in chronological log',
              onTap: () => $push(
                historyTimelineRoute,
                arguments: HistoryTimelineParameter(
                  focusDate: selectedDay.localDate,
                ),
              ),
            ),
            if (selectedDay.events.isEmpty)
              const HistoryRawStateBanner(
                isEmpty: true,
                emptyMessage: 'No individual play events recorded for this day',
              )
            else ...[
              const SizedBox(height: 4),
              Text('Chronological events', style: typography.bodyStrong),
              for (final event in selectedDay.events)
                HistoryRawInteractiveRow(
                  title: event.title,
                  subtitle:
                      '${formatLocalTime(event.startedAt)} · ${event.artist} · ${formatPlayOutcome(event.outcome)} · ${formatPlaySourceContext(event.sourceContext)}',
                  trailing: formatDurationMs(event.listenedMs),
                  onTap: () => $push(
                    historyEntityRoute,
                    arguments: HistoryEntityParameter(
                      kind: HistoryEntityKindSignal.track,
                      key: event.trackKey,
                      displayName: event.title,
                      contextNote: event.artist,
                    ),
                  ),
                ),
            ],
          ],
        ],
      ),
    );
  }

  Widget _buildBiggestDaysPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: 'Biggest days',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null || payload.biggestDays.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No standout listening days in this period',
            )
          else
            for (final day in payload.biggestDays)
              HistoryRawInteractiveRow(
                title: day.localDate,
                subtitle:
                    '${s.historyPlaysCount(day.plays)} · ${formatDurationMs(day.listenedMs)}',
                trailing: day.localDate == payload.selectedDay?.localDate
                    ? 'Selected'
                    : null,
                isSelected: day.localDate == payload.selectedDay?.localDate,
                onTap: () => _selectDate(day.localDate),
              ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return HistoryStageScrollView(
      builder: (context, isHorizontal) => [
        _buildDaysPane(context),
        _buildSelectedDayPane(context, isHorizontal),
        _buildBiggestDaysPane(context),
      ],
    );
  }
}
