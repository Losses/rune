import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import 'widgets/history_raw_widgets.dart';
import 'widgets/history_scoped_loader.dart';

class HistoryTastePage extends StatefulWidget {
  const HistoryTastePage({super.key});

  @override
  State<HistoryTastePage> createState() => _HistoryTastePageState();
}

class _HistoryTastePageState extends State<HistoryTastePage>
    with HistoryScopedLoaderMixin<HistoryTastePage, HistoryTastePayload> {
  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyDeepPageRequest;

  @override
  Future<HistoryTastePayload> loadHistoryData(HistoryPeriodScope scope) async {
    final scopeProvider = context.read<HistoryScopeProvider>();
    final response = await fetchHistoryDeepPage(
      scope,
      const HistoryDeepPageKindTaste(),
      todayLocalDate: scopeProvider.todayLocalDate,
    );
    final payload = response.payload;
    if (payload is HistoryDeepPagePayloadTaste) {
      return payload.value;
    }
    throw StateError('Unexpected deep-page payload for Taste');
  }

  Widget _buildSoundWorldsPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final typography = FluentTheme.of(context).typography;
    final secondaryColor = FluentTheme.of(
      context,
    ).resources.textFillColorSecondary;
    final payload = data;

    return HistoryStageSection(
      title: 'Sound worlds',
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null ||
              (payload.soundWorlds.isEmpty &&
                  payload.soundWorldTimeline.isEmpty))
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No sound world data available for this period',
            )
          else ...[
            if (payload.soundWorlds.isEmpty)
              const HistoryRawStateBanner(
                isEmpty: true,
                emptyMessage: 'No sound world shares recorded',
              )
            else
              for (final world in payload.soundWorlds)
                HistoryRawMetricRow(
                  label: world.sectorId,
                  value: formatPercent(world.sharePct),
                  detail:
                      '${s.historyPlaysCount(world.plays)} · ${formatDurationMs(world.listenedMs)}',
                ),
            if (payload.soundWorldTimeline.isNotEmpty) ...[
              const SizedBox(height: 8),
              Text('Timeline buckets', style: typography.bodyStrong),
              for (final bucket in payload.soundWorldTimeline) ...[
                Text(bucket.bucketLabel, style: typography.bodyStrong),
                if (bucket.sectors.isEmpty)
                  Text(
                    'No plays',
                    style: typography.caption?.copyWith(color: secondaryColor),
                  )
                else
                  for (final sector in bucket.sectors)
                    HistoryRawMetricRow(
                      label: sector.sectorId,
                      value: formatPercent(sector.sharePct),
                      detail:
                          '${s.historyPlaysCount(sector.plays)} · ${formatDurationMs(sector.listenedMs)}',
                    ),
                const SizedBox(height: 4),
              ],
            ],
          ],
        ],
      ),
    );
  }

  Widget _buildSeasonsPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: 'Through the seasons',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null || payload.seasons.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No seasonal breakdown available for this period',
            )
          else
            for (final season in payload.seasons)
              HistoryRawMetricRow(
                label: season.season,
                value: s.historyPlaysCount(season.plays),
                detail: formatDurationMs(season.listenedMs),
              ),
        ],
      ),
    );
  }

  Widget _buildReleaseYearsPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: 'Release years',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null || payload.releaseYears.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No release year data available for this period',
            )
          else
            for (final bucket in payload.releaseYears)
              HistoryRawMetricRow(
                label: '${bucket.releaseYear}',
                value: s.historyPlaysCount(bucket.plays),
                detail: s.historyUniqueTracksCount(bucket.uniqueTracks),
              ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return HistoryStageScrollView(
      builder: (context, isHorizontal) => [
        _buildSoundWorldsPane(context, isHorizontal),
        _buildSeasonsPane(context),
        _buildReleaseYearsPane(context),
      ],
    );
  }
}
