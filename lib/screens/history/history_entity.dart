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

class HistoryEntityPage extends StatefulWidget {
  const HistoryEntityPage({super.key});

  @override
  State<HistoryEntityPage> createState() => _HistoryEntityPageState();
}

class _HistoryEntityPageState extends State<HistoryEntityPage>
    with
        HistoryScopedLoaderMixin<
          HistoryEntityPage,
          HistoryEntityFlyoutResponse?
        > {
  HistoryEntityParameter? _parameter;
  bool _hasInitializedRoute = false;

  bool get _hasValidParameter =>
      _parameter != null && _parameter!.key.trim().isNotEmpty;

  @override
  bool get canLoadHistoryData => _hasValidParameter;

  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyEntityFlyoutRequest;

  @override
  void didChangeDependencies() {
    if (!_hasInitializedRoute) {
      _hasInitializedRoute = true;
      final rawArgs =
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter;
      _parameter = extractHistoryRouteParameter<HistoryEntityParameter>(
        rawArgs,
      );
    }
    super.didChangeDependencies();
  }

  @override
  Future<HistoryEntityFlyoutResponse?> loadHistoryData(
    HistoryPeriodScope scope,
  ) async {
    final param = _parameter;
    if (param == null || param.key.trim().isEmpty) {
      return null;
    }
    return fetchHistoryEntityFlyout(
      HistoryEntityRefSignal(kind: param.kind, key: param.key),
      scope,
      todayLocalDate: context.read<HistoryScopeProvider>().todayLocalDate,
    );
  }

  String _formatEntityKind(HistoryEntityKindSignal kind) {
    return switch (kind) {
      HistoryEntityKindSignal.artist => 'Artist',
      HistoryEntityKindSignal.album => 'Album',
      HistoryEntityKindSignal.track => 'Track',
    };
  }

  Widget _buildOverviewPane(BuildContext context) {
    final s = S.of(context);
    final param = _parameter;
    final hasValidParam = _hasValidParameter;
    final response = data;

    final resolvedTitle =
        (response != null && response.displayName.isNotEmpty)
            ? response.displayName
            : (hasValidParam && param!.displayName.isNotEmpty)
                ? param.displayName
                : 'Overview';

    return HistoryStageSection(
      title: resolvedTitle,
      child: HistoryRawPane(
        children: [
          if (!hasValidParam)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No history entity selected',
            )
          else if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (response == null)
            const HistoryRawStateBanner(isEmpty: true)
          else ...[
            HistoryRawMetricRow(
              label: 'Kind',
              value: _formatEntityKind(response.entity.kind),
            ),
            if (param!.contextNote != null && param.contextNote!.isNotEmpty)
              HistoryRawMetricRow(
                label: 'Context',
                value: param.contextNote!,
              ),
            HistoryRawMetricRow(
              label: 'Plays',
              value: '${response.plays}',
            ),
            HistoryRawMetricRow(
              label: 'Listened time',
              value: formatDurationMs(response.listenedMs),
            ),
            HistoryRawMetricRow(
              label: 'Completed plays',
              value: '${response.completedPlays}',
            ),
            HistoryRawMetricRow(
              label: 'Skipped plays',
              value: '${response.skippedPlays}',
            ),
            HistoryRawMetricRow(
              label: 'First played',
              value: response.firstPlayedDate ?? '\u2014',
            ),
            HistoryRawMetricRow(
              label: 'Last played',
              value: response.lastPlayedDate ?? '\u2014',
            ),
            if (param.kind == HistoryEntityKindSignal.track) ...[
              const SizedBox(height: 4),
              HistoryRawInteractiveRow(
                title: s.historyLocateInCosmos,
                subtitle: 'Focus this track in the Cosmos view',
                onTap: () => $push(
                  historyCosmosRoute,
                  arguments: HistoryCosmosParameter(focusTrackKey: param.key),
                ),
              ),
            ],
          ],
        ],
      ),
    );
  }

  Widget _buildTopTracksPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final response = data;

    return HistoryStageSection(
      title: s.historyTopTracks,
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!_hasValidParameter)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No history entity selected',
            )
          else if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (response == null || response.topTracks.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No related tracks recorded for this period',
            )
          else
            for (final item in response.topTracks)
              HistoryRawInteractiveRow(
                title: item.name,
                subtitle: s.historyPlaysCount(item.plays),
                trailing: formatDurationMs(item.listenedMs),
                onTap: () => $push(
                  historyEntityRoute,
                  arguments: HistoryEntityParameter(
                    kind: HistoryEntityKindSignal.track,
                    key: item.key,
                    displayName: item.name,
                  ),
                ),
              ),
        ],
      ),
    );
  }

  Widget _buildPlayStripPane(BuildContext context) {
    final s = S.of(context);
    final response = data;

    return HistoryStageSection(
      title: 'Play strip',
      child: HistoryRawPane(
        children: [
          if (!_hasValidParameter)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No history entity selected',
            )
          else if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (response == null || response.playStrip.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No play strip bins recorded for this period',
            )
          else
            for (final bin in response.playStrip)
              HistoryRawMetricRow(
                label: bin.startDate == bin.endDate
                    ? bin.startDate
                    : '${bin.startDate} – ${bin.endDate}',
                value: s.historyPlaysCount(bin.plays),
                detail: formatDurationMs(bin.listenedMs),
              ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final isTrack = _parameter?.kind == HistoryEntityKindSignal.track;
    return HistoryStageScrollView(
      builder: (context, isHorizontal) => [
        _buildOverviewPane(context),
        if (!isTrack) _buildTopTracksPane(context, isHorizontal),
        _buildPlayStripPane(context),
      ],
    );
  }
}
