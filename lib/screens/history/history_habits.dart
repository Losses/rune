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

class _SkipRouteBucketRange {
  const _SkipRouteBucketRange(this.label, this.startIndex, this.endIndex);

  final String label;
  final int startIndex;
  final int endIndex;
}

const List<_SkipRouteBucketRange> _skipRouteBucketRanges = [
  _SkipRouteBucketRange('0-15s', 0, 3),
  _SkipRouteBucketRange('15-30s', 3, 6),
  _SkipRouteBucketRange('30-60s', 6, 12),
  _SkipRouteBucketRange('1-2m', 12, 24),
  _SkipRouteBucketRange('2m+', 24, 36),
];

class HistoryHabitsPage extends StatefulWidget {
  const HistoryHabitsPage({super.key});

  @override
  State<HistoryHabitsPage> createState() => _HistoryHabitsPageState();
}

class _HistoryHabitsPageState extends State<HistoryHabitsPage>
    with HistoryScopedLoaderMixin<HistoryHabitsPage, HistoryHabitsPayload> {
  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyDeepPageRequest;

  @override
  Future<HistoryHabitsPayload> loadHistoryData(
    HistoryPeriodScope scope,
  ) async {
    final response = await fetchHistoryDeepPage(
      scope,
      const HistoryDeepPageKindHabits(),
      todayLocalDate: context.read<HistoryScopeProvider>().todayLocalDate,
    );
    final payload = response.payload;
    if (payload is HistoryDeepPagePayloadHabits) {
      return payload.value;
    }
    throw StateError('Unexpected deep-page payload for Habits');
  }

  int _sumSkipRouteRange(List<int> skipRoute, int start, int end) {
    if (start >= skipRoute.length) return 0;
    final clampedEnd = end < skipRoute.length ? end : skipRoute.length;
    int total = 0;
    for (int i = start; i < clampedEnd; i++) {
      total += skipRoute[i];
    }
    return total;
  }

  Widget _buildFinishingPane(BuildContext context) {
    final s = S.of(context);
    final typography = FluentTheme.of(context).typography;
    final payload = data;

    return HistoryStageSection(
      title: 'Finishing',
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
              label: 'Completion rate',
              value: formatPercent(payload.completionRate),
            ),
            HistoryRawMetricRow(
              label: 'Skip rate',
              value: formatPercent(payload.skipRate),
            ),
            if (payload.sourceWords.isEmpty)
              const HistoryRawStateBanner(
                isEmpty: true,
                emptyMessage: 'No playback source breakdown recorded',
              )
            else ...[
              const SizedBox(height: 4),
              Text('By source', style: typography.bodyStrong),
              for (final source in payload.sourceWords)
                HistoryRawMetricRow(
                  label: formatPlaySourceContext(source.context),
                  value: formatPercent(source.completionRate),
                  detail: s.historyCompletedRatio(
                    source.completedPlays,
                    source.plays,
                  ),
                ),
            ],
          ],
        ],
      ),
    );
  }

  Widget _buildSkipsPane(BuildContext context) {
    final typography = FluentTheme.of(context).typography;
    final payload = data;

    return HistoryStageSection(
      title: 'Skips',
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
              label: 'Played through',
              value: '${payload.playedThrough}',
            ),
            HistoryRawMetricRow(
              label: 'Partial',
              value: '${payload.partial}',
            ),
            HistoryRawMetricRow(
              label: 'Skipped',
              value: '${payload.skipped}',
            ),
            HistoryRawMetricRow(
              label: 'Median skip time',
              value: formatDurationMs(payload.medianSkipMs),
            ),
            HistoryRawMetricRow(
              label: 'Skip stretch',
              value: formatDurationMs(payload.skipStretchMs),
            ),
            const SizedBox(height: 4),
            Text('Skip buckets', style: typography.bodyStrong),
            for (final range in _skipRouteBucketRanges)
              HistoryRawMetricRow(
                label: range.label,
                value:
                    '${_sumSkipRouteRange(payload.skipRoute, range.startIndex, range.endIndex)}',
              ),
          ],
        ],
      ),
    );
  }

  Widget _buildCoverToCoverPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: 'Cover to cover',
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null || payload.coverToCoverAlbums.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No cover-to-cover albums recorded for this period',
            )
          else
            for (final album in payload.coverToCoverAlbums)
              HistoryRawInteractiveRow(
                title: album.title,
                subtitle:
                    '${album.artist} · ${s.historyCompletedRatio(album.completedPlays, album.plays)}',
                trailing: formatPercent(album.completionRate),
                onTap: () => $push(
                  historyEntityRoute,
                  arguments: HistoryEntityParameter(
                    kind: HistoryEntityKindSignal.album,
                    key: album.albumKey,
                    displayName: album.title,
                    contextNote: album.artist,
                  ),
                ),
              ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return HistoryStageScrollView(
      builder: (context, isHorizontal) => [
        _buildFinishingPane(context),
        _buildSkipsPane(context),
        _buildCoverToCoverPane(context, isHorizontal),
      ],
    );
  }
}
