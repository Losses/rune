import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/section/section_container.dart';
import 'history_route_parameters.dart';
import 'widgets/history_raw_widgets.dart';

class HistoryActivityPage extends StatefulWidget {
  const HistoryActivityPage({super.key});

  @override
  State<HistoryActivityPage> createState() => _HistoryActivityPageState();
}

class _HistoryActivityPageState extends State<HistoryActivityPage> {
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  HistoryActivityPayload? _payload;
  bool _isLoading = true;
  Object? _error;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scopeProvider = context.watch<HistoryScopeProvider>();
    final available = libraryRequestAvailable(
      context,
      (p) => p.historyDeepPageRequest,
      listen: true,
    );
    final scopeChanged = _activeScope != scopeProvider.scope;
    final libraryChanged =
        _activeLibraryGeneration != scopeProvider.libraryGeneration;
    final availabilityChanged = _isAvailable != available;

    if (!_hasInitialized ||
        scopeChanged ||
        libraryChanged ||
        availabilityChanged) {
      _hasInitialized = true;
      _activeScope = scopeProvider.scope;
      _activeLibraryGeneration = scopeProvider.libraryGeneration;
      _isAvailable = available;

      if (!available) {
        _requestGeneration++;
        _payload = null;
        _isLoading = false;
        _error = null;
      } else {
        unawaited(
          _loadActivity(
            scopeProvider.scope,
            todayLocalDate: scopeProvider.todayLocalDate,
          ),
        );
      }
    }
  }

  Future<void> _loadActivity(
    HistoryPeriodScope scope, {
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
        const HistoryDeepPageKindActivity(),
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _requestGeneration) return;

      final payload = response.payload;
      if (payload is HistoryDeepPagePayloadActivity) {
        setState(() {
          _payload = payload.value;
          _isLoading = false;
          _error = null;
        });
      } else {
        setState(() {
          _payload = null;
          _isLoading = false;
          _error = StateError('Unexpected deep-page payload for Activity');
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

  void _retry() {
    if (!_isAvailable) return;
    final scopeProvider = context.read<HistoryScopeProvider>();
    unawaited(
      _loadActivity(
        scopeProvider.scope,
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

  Widget _buildListeningPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: s.historyListening,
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
              label: 'Weekday plays',
              value: '${payload.weekdayPlays}',
              detail: formatDurationMs(payload.weekdayListenedMs),
            ),
            HistoryRawMetricRow(
              label: 'Weekend plays',
              value: '${payload.weekendPlays}',
              detail: formatDurationMs(payload.weekendListenedMs),
            ),
            HistoryRawMetricRow(
              label: 'Total sessions',
              value: '${payload.totalSessions}',
            ),
            HistoryRawMetricRow(
              label: 'Median session duration',
              value: formatDurationMs(payload.medianSessionMs),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildThroughTheWeekPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    int activeSlots = 0;
    int peakPlays = 0;
    int peakDow = 0;
    int peakHour = 0;
    final dayTotals = List<int>.filled(7, 0);

    if (payload != null) {
      final cells = payload.heatmap7x24;
      final limit = cells.length < 168 ? cells.length : 168;
      for (int i = 0; i < limit; i++) {
        final count = cells[i];
        if (count > 0) {
          activeSlots++;
          final dow = i ~/ 24;
          final hour = i % 24;
          dayTotals[dow] += count;
          if (count > peakPlays) {
            peakPlays = count;
            peakDow = dow;
            peakHour = hour;
          }
        }
      }
    }

    return SectionContainer(
      title: 'Through the week',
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
          else if (payload == null || activeSlots == 0)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No weekly activity slots recorded',
            )
          else ...[
            HistoryRawMetricRow(
              label: 'Peak slot',
              value:
                  '${formatWeekdayLabel(peakDow)} ${formatHourLabel(peakHour)}',
              detail: s.historyPlaysCount(peakPlays),
            ),
            HistoryRawMetricRow(
              label: 'Active hour slots',
              value: '$activeSlots / 168',
            ),
            for (int dow = 0; dow < 7; dow++)
              HistoryRawMetricRow(
                label: formatWeekdayLabel(dow),
                value: s.historyPlaysCount(dayTotals[dow]),
              ),
          ],
        ],
      ),
    );
  }

  Widget _buildLongestSessionsPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final typography = FluentTheme.of(context).typography;
    final secondaryColor = FluentTheme.of(
      context,
    ).resources.textFillColorSecondary;
    final payload = _payload;

    return SectionContainer(
      title: 'Longest sessions',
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
          else if (payload == null || payload.longestSessions.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No listening sessions recorded for this period',
            )
          else
            for (final session in payload.longestSessions) ...[
              Text(
                '${session.localDate} · ${formatDurationMs(session.listenedMs)}',
                style: typography.bodyStrong,
              ),
              Text(
                '${s.historyPlaysCount(session.plays)} · ${s.historySkippedCount(session.skippedPlays)} · ${formatLocalTime(session.startedAt)} – ${formatLocalTime(session.endedAt)}',
                style: typography.caption?.copyWith(color: secondaryColor),
              ),
              for (final segment in session.segments)
                HistoryRawInteractiveRow(
                  title: segment.title,
                  subtitle:
                      '${formatLocalTime(segment.startedAt)} · ${segment.artist} · ${formatPlayOutcome(segment.outcome)}',
                  trailing: formatDurationMs(segment.listenedMs),
                  onTap: () => $push(
                    historyEntityRoute,
                    arguments: HistoryEntityParameter(
                      kind: HistoryEntityKindSignal.track,
                      key: segment.trackKey,
                      displayName: segment.title,
                      contextNote: segment.artist,
                    ),
                  ),
                ),
              const SizedBox(height: 8),
            ],
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return HistoryStageScrollView(
      builder: (context, isHorizontal) => [
        _buildListeningPane(context, isHorizontal),
        _buildThroughTheWeekPane(context, isHorizontal),
        _buildLongestSessionsPane(context, isHorizontal),
      ],
    );
  }
}
