import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../widgets/section/section_container.dart';
import 'widgets/history_raw_widgets.dart';

class HistoryTastePage extends StatefulWidget {
  const HistoryTastePage({super.key});

  @override
  State<HistoryTastePage> createState() => _HistoryTastePageState();
}

class _HistoryTastePageState extends State<HistoryTastePage> {
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  HistoryTastePayload? _payload;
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
          _loadTaste(
            scopeProvider.scope,
            todayLocalDate: scopeProvider.todayLocalDate,
          ),
        );
      }
    }
  }

  Future<void> _loadTaste(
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
        const HistoryDeepPageKindTaste(),
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _requestGeneration) return;

      final payload = response.payload;
      if (payload is HistoryDeepPagePayloadTaste) {
        setState(() {
          _payload = payload.value;
          _isLoading = false;
          _error = null;
        });
      } else {
        setState(() {
          _payload = null;
          _isLoading = false;
          _error = StateError('Unexpected deep-page payload for Taste');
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
      _loadTaste(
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

  Widget _buildSoundWorldsPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final typography = FluentTheme.of(context).typography;
    final secondaryColor = FluentTheme.of(
      context,
    ).resources.textFillColorSecondary;
    final payload = _payload;

    return SectionContainer(
      title: 'Sound worlds',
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

  Widget _buildSeasonsPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: 'Through the seasons',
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

  Widget _buildReleaseYearsPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: 'Release years',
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
        _buildSeasonsPane(context, isHorizontal),
        _buildReleaseYearsPane(context, isHorizontal),
      ],
    );
  }
}
