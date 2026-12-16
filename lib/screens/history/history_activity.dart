import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import 'history_route_parameters.dart';
import 'widgets/history_raw_widgets.dart';
import 'widgets/history_scoped_loader.dart';

class HistoryActivityPage extends StatefulWidget {
  const HistoryActivityPage({super.key});

  @override
  State<HistoryActivityPage> createState() => _HistoryActivityPageState();
}

class _HistoryActivityPageState extends State<HistoryActivityPage>
    with HistoryScopedLoaderMixin<HistoryActivityPage, HistoryActivityPayload> {
  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyDeepPageRequest;

  @override
  Future<HistoryActivityPayload> loadHistoryData(
    HistoryPeriodScope scope,
  ) async {
    final scopeProvider = context.read<HistoryScopeProvider>();
    final response = await fetchHistoryDeepPage(
      scope,
      const HistoryDeepPageKindActivity(),
      todayLocalDate: scopeProvider.todayLocalDate,
    );
    final payload = response.payload;
    if (payload is HistoryDeepPagePayloadActivity) {
      return payload.value;
    }
    throw StateError('Unexpected deep-page payload for Activity');
  }

  Widget _buildListeningPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: s.historyListening,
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

  Widget _buildThroughTheWeekPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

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

    return HistoryStageSection(
      title: 'Through the week',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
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
    final typography = FluentTheme.of(context).typography;
    final secondaryColor = FluentTheme.of(
      context,
    ).resources.textFillColorSecondary;
    final payload = data;

    return HistoryStageSection(
      title: 'Longest sessions',
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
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
        _buildListeningPane(context),
        _buildThroughTheWeekPane(context),
        _buildLongestSessionsPane(context, isHorizontal),
      ],
    );
  }
}
