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

class HistoryTopChartsPage extends StatefulWidget {
  const HistoryTopChartsPage({super.key});

  @override
  State<HistoryTopChartsPage> createState() => _HistoryTopChartsPageState();
}

class _HistoryTopChartsPageState extends State<HistoryTopChartsPage> {
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  HistoryTopChartsPayload? _payload;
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
          _loadTopCharts(
            scopeProvider.scope,
            todayLocalDate: scopeProvider.todayLocalDate,
          ),
        );
      }
    }
  }

  Future<void> _loadTopCharts(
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
        const HistoryDeepPageKindTopCharts(),
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _requestGeneration) return;

      final payload = response.payload;
      if (payload is HistoryDeepPagePayloadTopCharts) {
        setState(() {
          _payload = payload.value;
          _isLoading = false;
          _error = null;
        });
      } else {
        setState(() {
          _payload = null;
          _isLoading = false;
          _error = StateError('Unexpected deep-page payload for Top charts');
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
      _loadTopCharts(
        scopeProvider.scope,
        todayLocalDate: scopeProvider.todayLocalDate,
      ),
    );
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

  SectionTitleOrientation _orientation(bool isHorizontal) => isHorizontal
      ? SectionTitleOrientation.vertical
      : SectionTitleOrientation.horizontal;

  EdgeInsets? _sectionPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(bottom: 24.0);

  EdgeInsets? _sectionChildPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(top: 32.0);

  Widget _buildArtistsPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: 'Artists',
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
                trailing: formatRankDelta(artist.rankDelta, artist.isNewEver),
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

  Widget _buildAlbumsPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: 'Albums',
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
                trailing: formatRankDelta(album.rankDelta, album.isNewEver),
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

  Widget _buildTracksPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: 'Tracks',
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
                trailing: formatRankDelta(track.rankDelta, track.isNewEver),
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
      builder: (context, isHorizontal) => [
        _buildArtistsPane(context, isHorizontal),
        _buildAlbumsPane(context, isHorizontal),
        _buildTracksPane(context, isHorizontal),
      ],
    );
  }
}
