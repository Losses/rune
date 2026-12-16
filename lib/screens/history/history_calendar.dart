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

class HistoryCalendarPage extends StatefulWidget {
  const HistoryCalendarPage({super.key});

  @override
  State<HistoryCalendarPage> createState() => _HistoryCalendarPageState();
}

class _HistoryCalendarPageState extends State<HistoryCalendarPage> {
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  String? _explicitSelectedDate;
  String? _loadedSelectedDate;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  HistoryCalendarPayload? _payload;
  bool _isLoading = true;
  Object? _error;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (ModalRoute.of(context)?.isCurrent == false) return;
    final scopeProvider = context.watch<HistoryScopeProvider>();
    final available = libraryRequestAvailable(
      context,
      (p) => p.historyDeepPageRequest,
      listen: true,
    );
    final scopeChanged = _hasInitialized && _activeScope != scopeProvider.scope;
    final libraryChanged =
        _hasInitialized &&
        _activeLibraryGeneration != scopeProvider.libraryGeneration;
    final availabilityChanged = _hasInitialized && _isAvailable != available;

    if (!_hasInitialized) {
      final rawArgs =
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter;
      final param = extractHistoryRouteParameter<HistoryCalendarParameter>(
        rawArgs,
      );
      if (param?.selectedDate != null && param!.selectedDate!.isNotEmpty) {
        _explicitSelectedDate = param.selectedDate;
      }
    } else if (scopeChanged || libraryChanged) {
      _explicitSelectedDate = null;
    }

    final targetDate =
        _explicitSelectedDate ?? scopeProvider.selectedCalendarDate;
    final dateChanged = _hasInitialized && _loadedSelectedDate != targetDate;

    if (!_hasInitialized ||
        scopeChanged ||
        libraryChanged ||
        availabilityChanged ||
        dateChanged) {
      _hasInitialized = true;
      _activeScope = scopeProvider.scope;
      _activeLibraryGeneration = scopeProvider.libraryGeneration;
      _isAvailable = available;
      _loadedSelectedDate = targetDate;

      if (!available) {
        _requestGeneration++;
        _payload = null;
        _isLoading = false;
        _error = null;
      } else {
        unawaited(
          _loadCalendar(
            scopeProvider.scope,
            selectedDate: targetDate,
            todayLocalDate: scopeProvider.todayLocalDate,
          ),
        );
      }
    }
  }

  Future<void> _loadCalendar(
    HistoryPeriodScope scope, {
    required String? selectedDate,
    required String todayLocalDate,
  }) async {
    final generation = ++_requestGeneration;
    setState(() {
      _payload = null;
      _isLoading = true;
      _error = null;
    });

    try {
      final response = await fetchHistoryDeepPage(
        scope,
        HistoryDeepPageKindCalendar(selectedDate: selectedDate),
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _requestGeneration) return;

      final payload = response.payload;
      if (payload is HistoryDeepPagePayloadCalendar) {
        setState(() {
          _payload = payload.value;
          _isLoading = false;
          _error = null;
        });
      } else {
        setState(() {
          _payload = null;
          _isLoading = false;
          _error = StateError('Unexpected deep-page payload for Calendar');
        });
      }
    } catch (error) {
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _payload = null;
        _isLoading = false;
        _error = error;
      });
    }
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
      if (_isAvailable) {
        unawaited(
          _loadCalendar(
            scopeProvider.scope,
            selectedDate: localDate,
            todayLocalDate: scopeProvider.todayLocalDate,
          ),
        );
      }
    }
  }

  void _retry() {
    if (!_isAvailable) return;
    final scopeProvider = context.read<HistoryScopeProvider>();
    unawaited(
      _loadCalendar(
        scopeProvider.scope,
        selectedDate:
            _explicitSelectedDate ??
            _loadedSelectedDate ??
            scopeProvider.selectedCalendarDate,
        todayLocalDate: scopeProvider.todayLocalDate,
      ),
    );
  }

  SectionTitleOrientation _orientation(bool isHorizontal) => isHorizontal
      ? SectionTitleOrientation.vertical
      : SectionTitleOrientation.horizontal;

  EdgeInsets? _sectionPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(bottom: 24.0);

  EdgeInsets? _sectionChildPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(top: 32.0);

  Widget _buildDaysPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final typography = FluentTheme.of(context).typography;
    final payload = _payload;
    final activeDays =
        payload?.days.where((day) => day.plays > 0).toList().reversed.toList() ??
        const <HistoryCalendarDayCell>[];

    return SectionContainer(
      title: 'Days',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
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
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final typography = FluentTheme.of(context).typography;
    final payload = _payload;
    final selectedDay = payload?.selectedDay;

    return SectionContainer(
      title: 'Selected day',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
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

  Widget _buildBiggestDaysPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: 'Biggest days',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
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
        _buildDaysPane(context, isHorizontal),
        _buildSelectedDayPane(context, isHorizontal),
        _buildBiggestDaysPane(context, isHorizontal),
      ],
    );
  }
}
