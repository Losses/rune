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

class HistoryTopChartsPage extends StatefulWidget {
  const HistoryTopChartsPage({super.key});

  @override
  State<HistoryTopChartsPage> createState() => _HistoryTopChartsPageState();
}

class _HistoryTopChartsPageState extends State<HistoryTopChartsPage>
    with
        HistoryScopedLoaderMixin<
          HistoryTopChartsPage,
          HistoryTopChartsPayload
        > {
  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyDeepPageRequest;

  @override
  Future<HistoryTopChartsPayload> loadHistoryData(
    HistoryPeriodScope scope,
  ) async {
    final scopeProvider = context.read<HistoryScopeProvider>();
    final response = await fetchHistoryDeepPage(
      scope,
      const HistoryDeepPageKindTopCharts(),
      todayLocalDate: scopeProvider.todayLocalDate,
    );
    final payload = response.payload;
    if (payload is HistoryDeepPagePayloadTopCharts) {
      return payload.value;
    }
    throw StateError('Unexpected deep-page payload for Top charts');
  }

  void _openEntity({
    required HistoryEntityKindSignal kind,
    required String key,
    required String displayName,
    String? contextNote,
  }) {
    $push(
      historyEntityRoute,
      arguments: HistoryEntityParameter(
        kind: kind,
        key: key,
        displayName: displayName,
        contextNote: contextNote,
      ),
    );
  }

  Widget _buildArtistsPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: 'Artists',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null || payload.artists.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No ranked artists for this period',
            )
          else
            for (final artist in payload.artists)
              HistoryRawInteractiveRow(
                title: '#${artist.rank} ${artist.name}',
                subtitle:
                    '${s.historyPlaysCount(artist.plays)} · ${formatDurationMs(artist.listenedMs)}',
                trailing: formatRankDelta(
                  artist.rankDelta,
                  artist.isNewEver,
                  newLabel: s.historyNewBadge,
                ),
                onTap: () => _openEntity(
                  kind: HistoryEntityKindSignal.artist,
                  key: artist.artistKey,
                  displayName: artist.name,
                ),
              ),
        ],
      ),
    );
  }

  Widget _buildAlbumsPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: 'Albums',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null || payload.albums.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No ranked albums for this period',
            )
          else
            for (final album in payload.albums)
              HistoryRawInteractiveRow(
                title: '#${album.rank} ${album.title}',
                subtitle:
                    '${album.artist} · ${s.historyPlaysCount(album.plays)} · ${formatDurationMs(album.listenedMs)}',
                trailing: formatRankDelta(
                  album.rankDelta,
                  album.isNewEver,
                  newLabel: s.historyNewBadge,
                ),
                onTap: () => _openEntity(
                  kind: HistoryEntityKindSignal.album,
                  key: album.albumKey,
                  displayName: album.title,
                  contextNote: album.artist,
                ),
              ),
        ],
      ),
    );
  }

  Widget _buildTracksPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: 'Tracks',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
          else if (payload == null || payload.tracks.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No ranked tracks for this period',
            )
          else
            for (final track in payload.tracks)
              HistoryRawInteractiveRow(
                title: '#${track.rank} ${track.title}',
                subtitle:
                    '${track.artist} · ${s.historyPlaysCount(track.plays)} · ${formatDurationMs(track.listenedMs)}',
                trailing: formatRankDelta(
                  track.rankDelta,
                  track.isNewEver,
                  newLabel: s.historyNewBadge,
                ),
                onTap: () => _openEntity(
                  kind: HistoryEntityKindSignal.track,
                  key: track.trackKey,
                  displayName: track.title,
                  contextNote: track.artist,
                ),
              ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return HistoryStageScrollView(
      builder: (context, _) => [
        _buildArtistsPane(context),
        _buildAlbumsPane(context),
        _buildTracksPane(context),
      ],
    );
  }
}
