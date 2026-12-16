import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/dialogs/show_history_period_dialog.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/section/section_container.dart';
import 'history_route_parameters.dart';
import 'widgets/history_raw_widgets.dart';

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
  int _coreGeneration = 0;
  int _lazyGeneration = 0;

  HistoryOverviewCoreResponse? _core;
  bool _isCoreLoading = true;
  Object? _coreError;

  HistoryOverviewLazyResponse? _lazy;
  bool _isLazyLoading = true;
  Object? _lazyError;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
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
        ),
      );
    } else if (jumpListBecameAvailable) {
      if (_isCoreLoading) {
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
  }) async {
    final generation = ++_requestGeneration;
    final coreGeneration = ++_coreGeneration;
    final lazyGeneration = ++_lazyGeneration;
    if (loadJumpList) {
      _pendingJumpListLoad = true;
    }

    setState(() {
      _core = null;
      _isCoreLoading = loadCore;
      _coreError = null;
      _lazy = null;
      _isLazyLoading = loadLazy;
      _lazyError = null;
    });

    if (loadCore) {
      await _loadCore(scope, todayLocalDate, coreGeneration);
      if (!mounted || generation != _requestGeneration) return;
    }

    if (loadLazy) {
      unawaited(_loadLazy(scope, todayLocalDate, lazyGeneration));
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
      if (!mounted || generation != _coreGeneration) return;
      setState(() {
        _core = response;
        _isCoreLoading = false;
        _coreError = null;
      });
    } catch (error) {
      if (!mounted || generation != _coreGeneration) return;
      setState(() {
        _core = null;
        _isCoreLoading = false;
        _coreError = error;
      });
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
      if (!mounted || generation != _lazyGeneration) return;
      setState(() {
        _lazy = response;
        _isLazyLoading = false;
        _lazyError = null;
      });
    } catch (error) {
      if (!mounted || generation != _lazyGeneration) return;
      setState(() {
        _lazy = null;
        _isLazyLoading = false;
        _lazyError = error;
      });
    }
  }

  void _retryCore() {
    if (!_isCoreAvailable) return;
    final scopeProvider = context.read<HistoryScopeProvider>();
    final generation = ++_coreGeneration;
    setState(() {
      _core = null;
      _isCoreLoading = true;
      _coreError = null;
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
    final generation = ++_lazyGeneration;
    setState(() {
      _lazy = null;
      _isLazyLoading = true;
      _lazyError = null;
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

  EdgeInsets _sectionPadding(bool isHorizontal) {
    return isHorizontal
        ? HorizontalSectionContainer.defaultPadding
        : const EdgeInsets.only(bottom: 24.0);
  }

  EdgeInsets _sectionChildPadding(bool isHorizontal) {
    return isHorizontal
        ? HorizontalSectionContainer.defaultChildPadding
        : const EdgeInsets.only(top: 32.0);
  }

  Widget _buildListeningSection(
    BuildContext context,
    bool isHorizontal,
    HistoryPeriodScope scope,
  ) {
    final s = S.of(context);
    final core = _core;
    final range = core?.resolvedRange.current;

    return HorizontalSectionContainer(
      title: s.historyListening,
      onTitleTap: () => $push(historyActivityRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isCoreLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_coreError != null)
            HistoryRawStateBanner(error: _coreError, onRetry: _retryCore)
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

  Widget _buildTopChartsSection(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final typography = FluentTheme.of(context).typography;
    final core = _core;

    return HorizontalSectionContainer(
      title: s.historyTopCharts,
      onTitleTap: () => $push(historyTopChartsRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isCoreLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_coreError != null)
            HistoryRawStateBanner(error: _coreError, onRetry: _retryCore)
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
                  trailing: formatRankDelta(artist.rankDelta, artist.isNewEver),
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
                  trailing: formatRankDelta(album.rankDelta, album.isNewEver),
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

  Widget _buildCosmosSection(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final core = _core;
    final lazy = _lazy;

    return HorizontalSectionContainer(
      title: s.historyCosmos,
      onTitleTap: () => $push(historyCosmosRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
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
    bool isHorizontal,
    HistoryScopeProvider scopeProvider,
  ) {
    final s = S.of(context);
    final jumpList = scopeProvider.jumpList;
    final core = _core;

    return HorizontalSectionContainer(
      title: s.historyTimeline,
      onTitleTap: () => $push(
        historyTimelineRoute,
        arguments: HistoryTimelineParameter(year: scopeProvider.activeYear),
      ),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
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

  Widget _buildTopTracksSection(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final core = _core;

    return HorizontalSectionContainer(
      title: s.historyTopTracks,
      onTitleTap: () => $push(historyTopChartsRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isCoreLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_coreError != null)
            HistoryRawStateBanner(error: _coreError, onRetry: _retryCore)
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

  Widget _buildSpreadSection(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final core = _core;
    final spread = core?.spread;

    return HorizontalSectionContainer(
      title: s.historySpread,
      onTitleTap: () => $push(historyTopChartsRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isCoreAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isCoreLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_coreError != null)
            HistoryRawStateBanner(error: _coreError, onRetry: _retryCore)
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

  Widget _buildCalendarSection(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final lazy = _lazy;

    return HorizontalSectionContainer(
      title: s.historyCalendar,
      onTitleTap: () => $push(historyCalendarRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLazyLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_lazyError != null)
            HistoryRawStateBanner(error: _lazyError, onRetry: _retryLazy)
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

  Widget _buildClockSection(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final lazy = _lazy;

    return HorizontalSectionContainer(
      title: s.historyClock,
      onTitleTap: () => $push(historyClockRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLazyLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_lazyError != null)
            HistoryRawStateBanner(error: _lazyError, onRetry: _retryLazy)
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

  Widget _buildTasteSection(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final lazy = _lazy;

    return HorizontalSectionContainer(
      title: s.historyTaste,
      onTitleTap: () => $push(historyTasteRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLazyLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_lazyError != null)
            HistoryRawStateBanner(error: _lazyError, onRetry: _retryLazy)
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

  Widget _buildHabitsSection(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final lazy = _lazy;

    return HorizontalSectionContainer(
      title: s.historyHabits,
      onTitleTap: () => $push(historyHabitsRoute),
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isLazyAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLazyLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_lazyError != null)
            HistoryRawStateBanner(error: _lazyError, onRetry: _retryLazy)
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
      builder: (context, isHorizontal) => [
        _buildListeningSection(context, isHorizontal, scope),
        _buildTopChartsSection(context, isHorizontal),
        _buildCosmosSection(context, isHorizontal),
        _buildTimelineSection(context, isHorizontal, scopeProvider),
        _buildTopTracksSection(context, isHorizontal),
        _buildSpreadSection(context, isHorizontal),
        _buildCalendarSection(context, isHorizontal),
        _buildClockSection(context, isHorizontal),
        _buildTasteSection(context, isHorizontal),
        _buildHabitsSection(context, isHorizontal),
      ],
    );
  }
}
