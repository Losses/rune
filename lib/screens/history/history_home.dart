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

class _AsyncChannel<T> {
  T? data;
  bool isLoading = true;
  Object? error;
  int generation = 0;

  int begin() {
    data = null;
    isLoading = true;
    error = null;
    return ++generation;
  }

  bool complete(int gen, T value) {
    if (gen != generation) return false;
    data = value;
    isLoading = false;
    error = null;
    return true;
  }

  bool fail(int gen, Object err) {
    if (gen != generation) return false;
    data = null;
    isLoading = false;
    error = err;
    return true;
  }

  void clear() {
    ++generation;
    data = null;
    isLoading = false;
    error = null;
  }
}

class HistoryHomePage extends StatefulWidget {
  const HistoryHomePage({super.key});

  @override
  State<HistoryHomePage> createState() => _HistoryHomePageState();
}

class _HistoryHomePageState extends State<HistoryHomePage> {
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isCoreAvailable = true;
  bool _isLazyAvailable = true;
  bool _isJumpListAvailable = false;
  bool _pendingJumpListLoad = false;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  final _AsyncChannel<HistoryOverviewCoreResponse> _core =
      _AsyncChannel<HistoryOverviewCoreResponse>();
  final _AsyncChannel<HistoryOverviewLazyResponse> _lazy =
      _AsyncChannel<HistoryOverviewLazyResponse>();

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (ModalRoute.of(context)?.isCurrent == false) return;

    final scopeProvider = context.watch<HistoryScopeProvider>();
    final coreAvailable = libraryRequestAvailable(
      context,
      (p) => p.historyOverviewCoreRequest,
      listen: true,
    );
    final lazyAvailable = libraryRequestAvailable(
      context,
      (p) => p.historyOverviewLazyRequest,
      listen: true,
    );
    final jumpListAvailable = libraryRequestAvailable(
      context,
      (p) => p.historyJumpListRequest,
      listen: true,
    );

    final wasInitialized = _hasInitialized;
    final wasJumpListAvailable = _isJumpListAvailable;
    final scopeChanged = _activeScope != scopeProvider.scope;
    final libraryChanged =
        _activeLibraryGeneration != scopeProvider.libraryGeneration;
    final availabilityChanged =
        _isCoreAvailable != coreAvailable || _isLazyAvailable != lazyAvailable;
    final jumpListBecameAvailable = !wasJumpListAvailable && jumpListAvailable;

    _isJumpListAvailable = jumpListAvailable;

    if (!wasInitialized ||
        scopeChanged ||
        libraryChanged ||
        availabilityChanged) {
      final shouldLoadJumpList =
          jumpListAvailable &&
          (!wasInitialized || libraryChanged || jumpListBecameAvailable);

      _hasInitialized = true;
      _activeScope = scopeProvider.scope;
      _activeLibraryGeneration = scopeProvider.libraryGeneration;
      _isCoreAvailable = coreAvailable;
      _isLazyAvailable = lazyAvailable;

      unawaited(
        _loadOverview(
          scopeProvider.scope,
          todayLocalDate: scopeProvider.todayLocalDate,
          loadCore: coreAvailable,
          loadLazy: lazyAvailable,
          loadJumpList: shouldLoadJumpList,
          notify: false,
        ),
      );
    } else if (jumpListBecameAvailable) {
      if (_core.isLoading) {
        _pendingJumpListLoad = true;
      } else {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!mounted) return;
          unawaited(
            context.read<HistoryScopeProvider>().ensureJumpListLoaded(),
          );
        });
      }
    }
  }

  Future<void> _loadOverview(
    HistoryPeriodScope scope, {
    required String todayLocalDate,
    required bool loadCore,
    required bool loadLazy,
    required bool loadJumpList,
    bool notify = true,
  }) async {
    final generation = ++_requestGeneration;
    if (loadJumpList) {
      _pendingJumpListLoad = true;
    }

    int? coreGeneration;
    int? lazyGeneration;
    void resetChannels() {
      if (loadCore) {
        coreGeneration = _core.begin();
      } else {
        _core.clear();
      }
      if (loadLazy) {
        lazyGeneration = _lazy.begin();
      } else {
        _lazy.clear();
      }
    }

    if (notify) {
      setState(resetChannels);
    } else {
      resetChannels();
    }

    if (coreGeneration != null) {
      await _loadCore(scope, todayLocalDate, coreGeneration!);
      if (!mounted || generation != _requestGeneration) return;
    }

    if (lazyGeneration != null) {
      unawaited(_loadLazy(scope, todayLocalDate, lazyGeneration!));
    }

    if (_pendingJumpListLoad && _isJumpListAvailable) {
      _pendingJumpListLoad = false;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || generation != _requestGeneration) return;
        unawaited(
          context.read<HistoryScopeProvider>().ensureJumpListLoaded(),
        );
      });
    }
  }

  Future<void> _loadCore(
    HistoryPeriodScope scope,
    String todayLocalDate,
    int generation,
  ) async {
    try {
      final response = await fetchHistoryOverviewCore(
        scope,
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _core.generation) return;
      setState(() {
        _core.complete(generation, response);
      });
    } catch (error) {
      if (!mounted || generation != _core.generation) return;
      setState(() {
        _core.fail(generation, error);
      });
    } finally {
      if (mounted &&
          generation == _core.generation &&
          _pendingJumpListLoad &&
          _isJumpListAvailable) {
        _pendingJumpListLoad = false;
        unawaited(context.read<HistoryScopeProvider>().ensureJumpListLoaded());
      }
    }
  }

  Future<void> _loadLazy(
    HistoryPeriodScope scope,
    String todayLocalDate,
    int generation,
  ) async {
    try {
      final response = await fetchHistoryOverviewLazy(
        scope,
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _lazy.generation) return;
      setState(() {
        _lazy.complete(generation, response);
      });
    } catch (error) {
      if (!mounted || generation != _lazy.generation) return;
      setState(() {
        _lazy.fail(generation, error);
      });
    }
  }

  void _retryCore() {
    if (!_isCoreAvailable) return;
    final scopeProvider = context.read<HistoryScopeProvider>();
    late final int generation;
    setState(() {
      generation = _core.begin();
    });
    unawaited(
      _loadCore(
        scopeProvider.scope,
        scopeProvider.todayLocalDate,
        generation,
      ),
    );
  }

  void _retryLazy() {
    if (!_isLazyAvailable) return;
    final scopeProvider = context.read<HistoryScopeProvider>();
    late final int generation;
    setState(() {
      generation = _lazy.begin();
    });
    unawaited(
      _loadLazy(
        scopeProvider.scope,
        scopeProvider.todayLocalDate,
        generation,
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

  Widget _buildListeningSection(
    BuildContext context,
    HistoryPeriodScope scope,
  ) {
    final s = S.of(context);
    final core = _core.data;
    final range = core?.resolvedRange.current;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyListening,
      onTitleTap: () => $push(historyActivityRoute),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_core.isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_core.error != null)
            HistoryRawStateBanner(error: _core.error, onRetry: _retryCore)
          else if (core == null || core.plays == 0)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No listening activity recorded for this period',
            )
          else ...[
            HistoryRawMetricRow(
              label: s.historyPeriodScope,
              value: formatHistoryPeriodScope(context, scope),
              detail: range != null
                  ? '${range.startDate} to ${range.endDate}'
                  : null,
            ),
            HistoryRawMetricRow(
              label: 'Plays',
              value: '${core.plays}',
              detail:
                  'Prev: ${core.prevPlays} (${formatDeltaPct(core.playsDeltaPct)})',
            ),
            HistoryRawMetricRow(
              label: 'Listened time',
              value: formatDurationMs(core.listenedMs),
              detail:
                  'Prev: ${formatDurationMs(core.prevListenedMs)} (${formatDeltaPct(core.listenedMsDeltaPct)})',
            ),
            HistoryRawMetricRow(
              label: 'Completed / Partial / Skipped',
              value:
                  '${core.completedPlays} / ${core.partialPlays} / ${core.skippedPlays}',
            ),
            HistoryRawMetricRow(
              label: 'Active days',
              value: '${core.activeDays}',
            ),
            HistoryRawMetricRow(
              label: 'Unique tracks',
              value: '${core.uniqueTracks}',
            ),
            HistoryRawMetricRow(
              label: 'Unique artists',
              value: '${core.uniqueArtists}',
            ),
            HistoryRawMetricRow(
              label: 'Unique albums',
              value: '${core.uniqueAlbums}',
            ),
            HistoryRawInteractiveRow(
              title: s.historyOpenActivity,
              subtitle: 'Weekly breakdown and longest sessions',
              onTap: () => $push(historyActivityRoute),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildTopChartsSection(BuildContext context) {
    final s = S.of(context);
    final typography = FluentTheme.of(context).typography;
    final core = _core.data;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyTopCharts,
      onTitleTap: () => $push(historyTopChartsRoute),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_core.isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_core.error != null)
            HistoryRawStateBanner(error: _core.error, onRetry: _retryCore)
          else if (core == null ||
              (core.topArtists.isEmpty && core.topAlbums.isEmpty))
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No chart entries for this period',
            )
          else ...[
            if (core.topArtists.isNotEmpty) ...[
              Text('Top artists', style: typography.bodyStrong),
              for (final artist in core.topArtists.take(5))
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
            if (core.topAlbums.isNotEmpty) ...[
              const SizedBox(height: 4),
              Text('Top albums', style: typography.bodyStrong),
              for (final album in core.topAlbums.take(5))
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
            HistoryRawInteractiveRow(
              title: s.historyOpenTopCharts,
              subtitle: 'Full ranked artists, albums, and tracks',
              onTap: () => $push(historyTopChartsRoute),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildCosmosSection(BuildContext context) {
    final s = S.of(context);
    final core = _core.data;
    final lazy = _lazy.data;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyCosmos,
      onTitleTap: () => $push(historyCosmosRoute),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable && !_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else ...[
            HistoryRawMetricRow(
              label: 'Unique tracks in scope',
              value: core != null ? '${core.uniqueTracks}' : '\u2014',
            ),
            HistoryRawMetricRow(
              label: 'Sound worlds detected',
              value: lazy != null ? '${lazy.soundWorldShares.length}' : '\u2014',
            ),
            HistoryRawInteractiveRow(
              title: s.historyOpenCosmos,
              subtitle: 'Explore semantic starfield and sound world overlays',
              onTap: () => $push(historyCosmosRoute),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildTimelineSection(
    BuildContext context,
    HistoryScopeProvider scopeProvider,
  ) {
    final s = S.of(context);
    final jumpList = scopeProvider.jumpList;
    final core = _core.data;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyTimeline,
      onTitleTap: () => $push(
        historyTimelineRoute,
        arguments: HistoryTimelineParameter(year: scopeProvider.activeYear),
      ),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable && !_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else ...[
            HistoryRawMetricRow(
              label: 'Active year',
              value: '${scopeProvider.activeYear}',
            ),
            HistoryRawMetricRow(
              label: 'Active days in scope',
              value: core != null ? '${core.activeDays}' : '\u2014',
            ),
            if (jumpList != null) ...[
              HistoryRawMetricRow(
                label: 'Total recorded plays',
                value: '${jumpList.totalPlays}',
              ),
              if (jumpList.earliestDate != null && jumpList.latestDate != null)
                HistoryRawMetricRow(
                  label: 'History span',
                  value: '${jumpList.earliestDate} to ${jumpList.latestDate}',
                ),
            ],
            HistoryRawInteractiveRow(
              title: s.historyOpenTimeline,
              subtitle: 'Browse day-by-day chronological listening log',
              onTap: () => $push(
                historyTimelineRoute,
                arguments: HistoryTimelineParameter(
                  year: scopeProvider.activeYear,
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildTopTracksSection(BuildContext context) {
    final s = S.of(context);
    final core = _core.data;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyTopTracks,
      onTitleTap: () => $push(historyTopChartsRoute),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_core.isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_core.error != null)
            HistoryRawStateBanner(error: _core.error, onRetry: _retryCore)
          else if (core == null || core.topTracks.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No top tracks for this period',
            )
          else
            for (final track in core.topTracks.take(8))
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

  Widget _buildSpreadSection(BuildContext context) {
    final s = S.of(context);
    final core = _core.data;
    final spread = core?.spread;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historySpread,
      onTitleTap: () => $push(historyTopChartsRoute),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_core.isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_core.error != null)
            HistoryRawStateBanner(error: _core.error, onRetry: _retryCore)
          else if (spread == null || core!.plays == 0)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No new vs returning breakdown available',
            )
          else ...[
            HistoryRawMetricRow(
              label: 'New plays',
              value: '${spread.newPlays}',
              detail: formatPercent(spread.newPlaysPct),
            ),
            HistoryRawMetricRow(
              label: 'Returning plays',
              value: '${spread.returningPlays}',
              detail: formatPercent(spread.returningPlaysPct),
            ),
            HistoryRawMetricRow(
              label: 'New tracks',
              value: '${spread.newTracks}',
            ),
            HistoryRawMetricRow(
              label: 'Returning tracks',
              value: '${spread.returningTracks}',
            ),
            HistoryRawMetricRow(
              label: 'New artists',
              value: '${spread.newArtists}',
              detail: formatPercent(spread.newArtistsPct),
            ),
            HistoryRawMetricRow(
              label: 'Returning artists',
              value: '${spread.returningArtists}',
              detail: formatPercent(spread.returningArtistsPct),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildCalendarSection(BuildContext context) {
    final s = S.of(context);
    final lazy = _lazy.data;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyCalendar,
      onTitleTap: () => $push(historyCalendarRoute),
      child: HistoryRawPane(
        children: [
          if (!_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_lazy.isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_lazy.error != null)
            HistoryRawStateBanner(error: _lazy.error, onRetry: _retryLazy)
          else if (lazy == null)
            const HistoryRawStateBanner(isEmpty: true)
          else ...[
            HistoryRawMetricRow(
              label: 'Active days',
              value: '${lazy.activeDays}',
            ),
            HistoryRawMetricRow(
              label: 'Longest streak',
              value: s.historyDaysCount(lazy.longestStreak),
            ),
            HistoryRawInteractiveRow(
              title: s.historyOpenCalendar,
              subtitle: 'Inspect active dates, biggest days, and day events',
              onTap: () => $push(historyCalendarRoute),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildClockSection(BuildContext context) {
    final s = S.of(context);
    final lazy = _lazy.data;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyClock,
      onTitleTap: () => $push(historyClockRoute),
      child: HistoryRawPane(
        children: [
          if (!_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_lazy.isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_lazy.error != null)
            HistoryRawStateBanner(error: _lazy.error, onRetry: _retryLazy)
          else if (lazy == null ||
              lazy.activeDays == 0 ||
              lazy.hourlyPlays.every((c) => c == 0))
            const HistoryRawStateBanner(isEmpty: true)
          else ...[
            HistoryRawMetricRow(
              label: 'Peak hour',
              value: formatHourLabel(lazy.peakHour),
            ),
            for (final daypart in lazy.dayparts)
              HistoryRawMetricRow(
                label:
                    '${daypart.name} (${formatHourLabel(daypart.startHour)}–${formatHourLabel(daypart.endHour)})',
                value: s.historyPlaysCount(daypart.plays),
                detail: formatPercent(daypart.sharePct),
              ),
            HistoryRawInteractiveRow(
              title: s.historyOpenClock,
              subtitle: 'Hourly distribution and time-of-day details',
              onTap: () => $push(historyClockRoute),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildTasteSection(BuildContext context) {
    final s = S.of(context);
    final lazy = _lazy.data;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyTaste,
      onTitleTap: () => $push(historyTasteRoute),
      child: HistoryRawPane(
        children: [
          if (!_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_lazy.isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_lazy.error != null)
            HistoryRawStateBanner(error: _lazy.error, onRetry: _retryLazy)
          else if (lazy == null || lazy.soundWorldShares.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No sound world breakdown available',
            )
          else ...[
            for (final share in lazy.soundWorldShares.take(8))
              HistoryRawMetricRow(
                label: share.sectorId,
                value: formatPercent(share.sharePct),
                detail:
                    '${s.historyPlaysCount(share.plays)} · ${formatDurationMs(share.listenedMs)}',
              ),
            HistoryRawInteractiveRow(
              title: s.historyOpenTaste,
              subtitle: 'Sound worlds, release eras, and tone profile',
              onTap: () => $push(historyTasteRoute),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildHabitsSection(BuildContext context) {
    final s = S.of(context);
    final lazy = _lazy.data;

    return HistoryStageSection(
      desktopOrientation: SectionTitleOrientation.horizontal,
      title: s.historyHabits,
      onTitleTap: () => $push(historyHabitsRoute),
      child: HistoryRawPane(
        children: [
          if (!_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_lazy.isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_lazy.error != null)
            HistoryRawStateBanner(error: _lazy.error, onRetry: _retryLazy)
          else if (lazy == null ||
              lazy.activeDays == 0 ||
              lazy.hourlyPlays.every((c) => c == 0))
            const HistoryRawStateBanner(isEmpty: true)
          else ...[
            HistoryRawMetricRow(
              label: 'Completion rate',
              value: formatPercent(lazy.completionRate),
            ),
            HistoryRawMetricRow(
              label: 'Skip rate',
              value: formatPercent(lazy.skipRate),
            ),
            HistoryRawMetricRow(
              label: 'Median skip time',
              value: formatDurationMs(lazy.medianSkipMs),
            ),
            HistoryRawMetricRow(
              label: 'Top source context',
              value: formatPlaySourceContext(lazy.topSourceContext),
            ),
            HistoryRawInteractiveRow(
              title: s.historyOpenHabits,
              subtitle: 'Completion habits, skip patterns, and playback sources',
              onTap: () => $push(historyHabitsRoute),
            ),
          ],
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final scopeProvider = context.watch<HistoryScopeProvider>();
    final scope = scopeProvider.scope;

    return HistoryStageScrollView(
      builder: (context, _) => [
        _buildListeningSection(context, scope),
        _buildTopChartsSection(context),
        _buildCosmosSection(context),
        _buildTimelineSection(context, scopeProvider),
        _buildTopTracksSection(context),
        _buildSpreadSection(context),
        _buildCalendarSection(context),
        _buildClockSection(context),
        _buildTasteSection(context),
        _buildHabitsSection(context),
      ],
    );
  }
}
