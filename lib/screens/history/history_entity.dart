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

class HistoryEntityPage extends StatefulWidget {
  const HistoryEntityPage({super.key});

  @override
  State<HistoryEntityPage> createState() => _HistoryEntityPageState();
}

class _HistoryEntityPageState extends State<HistoryEntityPage> {
  HistoryEntityParameter? _parameter;
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  HistoryEntityFlyoutResponse? _response;
  bool _isLoading = false;
  Object? _error;

  bool get _hasValidParameter =>
      _parameter != null && _parameter!.key.trim().isNotEmpty;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_hasInitialized) {
      final rawArgs =
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter;
      _parameter = extractHistoryRouteParameter<HistoryEntityParameter>(
        rawArgs,
      );
    }

    final scopeProvider = context.watch<HistoryScopeProvider>();
    final available = libraryRequestAvailable(
      context,
      (p) => p.historyEntityFlyoutRequest,
      listen: true,
    );
    final param = _parameter;
    if (param == null || param.key.trim().isEmpty) {
      _hasInitialized = true;
      _isAvailable = available;
      _response = null;
      _isLoading = false;
      _error = null;
      return;
    }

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
        _response = null;
        _isLoading = false;
        _error = null;
      } else {
        unawaited(
          _loadEntity(
            param,
            scopeProvider.scope,
            todayLocalDate: scopeProvider.todayLocalDate,
          ),
        );
      }
    }
  }

  Future<void> _loadEntity(
    HistoryEntityParameter param,
    HistoryPeriodScope scope, {
    required String todayLocalDate,
  }) async {
    final generation = ++_requestGeneration;
    setState(() {
      _response = null;
      _isLoading = true;
      _error = null;
    });

    try {
      final response = await fetchHistoryEntityFlyout(
        HistoryEntityRefSignal(kind: param.kind, key: param.key),
        scope,
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _response = response;
        _isLoading = false;
        _error = null;
      });
    } catch (error) {
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _response = null;
        _isLoading = false;
        _error = error;
      });
    }
  }

  void _retry() {
    final param = _parameter;
    if (param == null || param.key.trim().isEmpty || !_isAvailable) return;
    final scopeProvider = context.read<HistoryScopeProvider>();
    unawaited(
      _loadEntity(
        param,
        scopeProvider.scope,
        todayLocalDate: scopeProvider.todayLocalDate,
      ),
    );
  }

  String _formatEntityKind(HistoryEntityKindSignal kind) {
    return switch (kind) {
      HistoryEntityKindSignal.artist => 'Artist',
      HistoryEntityKindSignal.album => 'Album',
      HistoryEntityKindSignal.track => 'Track',
    };
  }

  SectionTitleOrientation _orientation(bool isHorizontal) => isHorizontal
      ? SectionTitleOrientation.vertical
      : SectionTitleOrientation.horizontal;

  EdgeInsets? _sectionPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(bottom: 24.0);

  EdgeInsets? _sectionChildPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(top: 32.0);

  Widget _buildOverviewPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final param = _parameter;
    final hasValidParam = _hasValidParameter;
    final response = _response;

    final resolvedTitle =
        (response != null && response.displayName.isNotEmpty)
            ? response.displayName
            : (hasValidParam && param!.displayName.isNotEmpty)
                ? param.displayName
                : 'Overview';

    return SectionContainer(
      title: resolvedTitle,
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!hasValidParam)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No history entity selected',
            )
          else if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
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
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final response = _response;

    return SectionContainer(
      title: s.historyTopTracks,
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!_hasValidParameter)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No history entity selected',
            )
          else if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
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

  Widget _buildPlayStripPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final response = _response;

    return SectionContainer(
      title: 'Play strip',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_hasValidParameter)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No history entity selected',
            )
          else if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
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
        _buildOverviewPane(context, isHorizontal),
        if (!isTrack) _buildTopTracksPane(context, isHorizontal),
        _buildPlayStripPane(context, isHorizontal),
      ],
    );
  }
}
