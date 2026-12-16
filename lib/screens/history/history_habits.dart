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

class _HistoryHabitsPageState extends State<HistoryHabitsPage> {
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  HistoryHabitsPayload? _payload;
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
          _loadHabits(
            scopeProvider.scope,
            todayLocalDate: scopeProvider.todayLocalDate,
          ),
        );
      }
    }
  }

  Future<void> _loadHabits(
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
        const HistoryDeepPageKindHabits(),
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _requestGeneration) return;

      final payload = response.payload;
      if (payload is HistoryDeepPagePayloadHabits) {
        setState(() {
          _payload = payload.value;
          _isLoading = false;
          _error = null;
        });
      } else {
        setState(() {
          _payload = null;
          _isLoading = false;
          _error = StateError('Unexpected deep-page payload for Habits');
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
      _loadHabits(
        scopeProvider.scope,
        todayLocalDate: scopeProvider.todayLocalDate,
      ),
    );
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

  SectionTitleOrientation _orientation(bool isHorizontal) => isHorizontal
      ? SectionTitleOrientation.vertical
      : SectionTitleOrientation.horizontal;

  EdgeInsets? _sectionPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(bottom: 24.0);

  EdgeInsets? _sectionChildPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(top: 32.0);

  Widget _buildFinishingPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final typography = FluentTheme.of(context).typography;
    final payload = _payload;

    return SectionContainer(
      title: 'Finishing',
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

  Widget _buildSkipsPane(BuildContext context, bool isHorizontal) {
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final typography = FluentTheme.of(context).typography;
    final payload = _payload;

    return SectionContainer(
      title: 'Skips',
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
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: 'Cover to cover',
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
        _buildFinishingPane(context, isHorizontal),
        _buildSkipsPane(context, isHorizontal),
        _buildCoverToCoverPane(context, isHorizontal),
      ],
    );
  }
}
