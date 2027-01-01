import 'dart:async';

import 'package:flutter/foundation.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/api/history/cosmos_library.dart';
import '../../../widgets/track_list/utils/internal_media_file.dart';
import '../widgets/cosmos_sidebar.dart';
import 'cosmos_map.dart';

/// Ancillary requests can be unavailable independently on older nodes.
typedef CosmosAccess = ({
  bool metadata,
  bool resolve,
  bool steering,
  bool playlists,
  bool months,
  bool history,
  bool playback,
});

/// A single map visit. All caches and in-flight responses belong to the same
/// period and library. Changing either disposes this controller.
class CosmosController extends ChangeNotifier {
  CosmosController({
    required this.library,
    required this.scope,
    required this.today,
    required this.map,
    required CosmosAccess access,
    required this.sidebar,
    this.date,
  }) : _access = access,
       selected = map.brightest,
       _mode = sidebar.mode {
    sidebar.addListener(_panelChanged);
  }

  final CosmosLibrary library;
  final HistoryPeriodScope scope;

  /// The date of the displayed map. Journeys use it until the next map commits.
  String today;
  late String _requestedDay = today;
  final CosmosSidebarController sidebar;
  final String? date;
  CosmosAccess _access;

  /// Permissions for the current library and active playback device.
  CosmosAccess get access => _access;

  /// Invoked synchronously before a user-initiated action mutates state.
  VoidCallback? onUserInteraction;
  CosmosMap map;
  CosmosLens lens = CosmosLens.semantic;
  CosmosLens? pendingLens;
  CosmosLens? _failedLens;
  String? _failedFocusKey;
  int selected;

  /// A monthly centroid and its representative track can have the same ID
  /// but different coordinates. Track which of the two the user picked.
  bool inspecting = false;
  List<int> nearby = [];
  final weights = <CosmosTrait, int>{};
  // Cache file IDs, not row indices, across lens changes. A trit for each of
  // the eight controls makes the key independent of the order of edits.
  final _matches = <(int, int), List<int>>{};
  final _metadata = <int, InternalMediaFile>{};
  final _pathLabels = <int, ({String title, String artist})>{};
  List<Playlist>? playlists;
  List<HistorySessionSummary>? sessions;
  List<CosmosStop> monthStops = [];
  List<CosmosStop> stops = [];
  int stop = 0;
  String? pathId;
  PlaylistOccurrenceCursor? _more;
  bool get hasMore => _more != null;
  bool missing = false;
  bool loadingPanel = false;
  bool loadingSessions = false;
  bool loadingTracks = false;

  /// A new seed can be highlighted immediately, before its camera pair exists.
  bool get awaitingNeighbors =>
      loadingTracks &&
      stops.isEmpty &&
      nearby.isEmpty &&
      access.steering &&
      map.world(selected) != null;

  /// Prevents the initial background neighbor lookup from refitting the
  /// camera away from the pose where the Hero transition just landed.
  bool _suppressInitialNearbyRefit = false;
  bool get suppressInitialNearbyRefit => _suppressInitialNearbyRefit;

  Object? trackError;
  Object? panelError;
  Object? sessionsError;
  Object? lensError;

  /// A failed lookup can be retried. A successful lookup with no matching
  /// star is reported separately by [missing].
  bool get canRetryMap =>
      _failedFocusKey != null || trackError != null || lensError != null;

  int _selection = 0;
  int _metadataGeneration = 0;
  bool _resolving = false;
  int _route = 0;
  int _sessionsGeneration = 0;
  int _projection = 0;
  int? _monthlyProjectionRoute;
  bool _disposed = false;
  bool _openingDay = false;
  String? _playlistId;
  String? _sessionId;
  String? _preservedMonth;
  int? _preservedStep;
  String? get _selectedMonth =>
      pathId == 'months' && stop >= 0 && stop < stops.length
      ? stops[stop].month?.yearMonth
      : null;
  bool get preservingMonth => _preservedMonth != null;

  /// True when viewing a specific session trajectory inside Journeys.
  bool get showingSession =>
      _mode == CosmosSidebarMode.journeys &&
      pathId != null &&
      pathId != 'months' &&
      pathId != 'date';

  /// True when viewing monthly journeys (or when months are unavailable).
  bool get bySession => pathId != 'date' && (showingSession || !access.months);

  /// True when steering traits can adjust the nearby tracks list.
  bool get canSteer => access.steering && map.world(selected) != null;

  /// Nearby (when steerable), playlists, and unified Journeys (months +
  /// nested sessions) each have a secondary left column.
  bool get twoColumns =>
      !sidebar.showingHome &&
      ((_mode == CosmosSidebarMode.nearby && canSteer) ||
          _mode == CosmosSidebarMode.routes ||
          (_mode == CosmosSidebarMode.journeys && pathId != 'date'));

  bool get _canListSessions => access.resolve && access.history;
  bool _openingPath = false;
  int _categoryRevision = 0;
  CosmosSidebarMode _mode = CosmosSidebarMode.nearby;

  /// Update the current lens in place while preserving the exploration session.
  void updateToday(String next) {
    if (_disposed || _requestedDay == next) return;
    _requestedDay = next;
    unawaited(_loadProjection(pendingLens ?? lens));
  }

  /// Refresh only affected data. Switching playback devices, for example,
  /// must not reset the lens, drawer, selection or camera.
  void updateAccess(CosmosAccess next) {
    if (_disposed || access == next) return;
    final old = access;
    final hadSessions = _canListSessions;
    final wasSession = bySession || pathId == 'date';
    _access = next;
    if (!next.metadata && old.metadata) {
      _metadataGeneration++;
      _metadata.clear();
      if (pathId == 'date') _pathLabels.clear();
    }
    if (!next.steering) {
      weights.clear();
      _matches.clear();
    }
    if (!next.playlists) {
      playlists = null;
      _playlistId = null;
    }
    if (!_canListSessions) {
      _sessionsGeneration++;
      sessions = null;
      sessionsError = null;
      loadingSessions = false;
      _sessionId = null;
    }
    if (!next.months) {
      monthStops = [];
    }
    final lostPath = switch (_mode) {
      CosmosSidebarMode.nearby => false,
      CosmosSidebarMode.routes => old.playlists && !next.playlists,
      CosmosSidebarMode.journeys =>
        wasSession
            ? hadSessions && !_canListSessions
            : old.months && !next.months,
    };
    if (lostPath) {
      _clearPath();
      sidebar.dismissDetail();
    }
    if (!sidebar.showingHome && sidebar.level == 1) _ensurePath();
    final rerank = old.steering != next.steering && stops.isEmpty;
    if (!_resolving &&
        _failedFocusKey == null &&
        (lostPath || rerank || old.metadata != next.metadata)) {
      unawaited(refreshTracks(keepNeighbors: !rerank));
    } else {
      notifyListeners();
    }
  }

  /// Metadata is fetched only for the active selection and its neighbors.
  InternalMediaFile? get track => _metadata[map.id(selected)];

  /// The route label remains available when a long path evicts track metadata.
  String? title(int fileId) =>
      _metadata[fileId]?.title ?? _pathLabels[fileId]?.title;
  String? artist(int fileId) =>
      _metadata[fileId]?.artist ?? _pathLabels[fileId]?.artist;

  /// Resolve a deep link before using the current player track or brightest star.
  Future<void> start({int? fileId, String? key, bool explicit = false}) async {
    if (date != null && access.resolve && access.history) {
      // A direct calendar jump does not need a parallel session browser or
      // a now-playing lookup. Load sessions only when returning to the list.
      _openingDay = true;
      sidebar.openPanel(CosmosSidebarMode.journeys);
      _panelChanged();
      _openingDay = false;
      await openPath('date', preview: true);
      return;
    }
    final generation = ++_selection;
    _failedFocusKey = null;
    trackError = null;
    missing = false;
    if (fileId == null && key != null && key.isNotEmpty && access.resolve) {
      _resolving = true;
      loadingTracks = true;
      notifyListeners();
      try {
        final resolved = await library.resolve([key]);
        if (access.resolve) fileId = resolved[key];
      } catch (error) {
        if (_disposed || generation != _selection) return;
        if (explicit) {
          // Keep the original key for retry. Loading the brightest track's
          // controls here could offer playback of a different recording.
          _failedFocusKey = key;
          trackError = error;
          loadingTracks = false;
          _panelChanged();
          return;
        }
      } finally {
        if (generation == _selection) _resolving = false;
      }
    }
    if (_disposed || generation != _selection) return;
    final index = fileId == null ? null : map.indexOf(fileId);
    missing = explicit && index == null;
    selected = index ?? map.brightest;
    _suppressInitialNearbyRefit =
        !explicit && selected == map.brightest && stops.isEmpty;
    _panelChanged();
    await refreshTracks();
  }

  /// Retry only the failed operation, preserving the visible map until success.
  Future<void> retryMap() async {
    _suppressInitialNearbyRefit = false;
    if (_failedFocusKey case final key?) {
      await start(key: key, explicit: true);
    } else if (lensError != null && _failedLens != null) {
      await _loadProjection(_failedLens!);
    } else if (trackError != null) {
      await refreshTracks();
    }
  }

  /// Change lenses without blanking the current map. Ignore old responses
  /// when a second shortcut arrives before the first query completes.
  Future<void> changeLens(CosmosLens next) async {
    onUserInteraction?.call();
    if (map.analyzed == 0 || pendingLens == next) return;
    await _loadProjection(next);
  }

  Future<void> _loadProjection(CosmosLens next) async {
    _suppressInitialNearbyRefit = false;
    final day = _requestedDay;
    final generation = ++_projection;
    pendingLens = next == lens && today == day ? null : next;
    lensError = null;
    _failedLens = null;
    final reloadingMonths = pathId == 'months' && pendingLens != null;
    final routeGeneration = reloadingMonths ? ++_route : null;
    if (reloadingMonths) {
      _monthlyProjectionRoute = routeGeneration;
      _preservedMonth ??= _selectedMonth;
      _preservedStep ??= stop;
      loadingPanel = true;
      panelError = null;
    }
    if (pendingLens == null) {
      if (_monthlyProjectionRoute != null &&
          _monthlyProjectionRoute == _route &&
          pathId == 'months') {
        loadingPanel = false;
        _monthlyProjectionRoute = null;
        _preservedMonth = null;
        _preservedStep = null;
      }
      notifyListeners();
      return;
    }
    notifyListeners();
    try {
      final changedDay = day != today;
      CosmosInitResponse? raw;
      Object? mapError;
      List<CosmosMonthlyStop>? monthRows;
      Object? monthsError;
      if (reloadingMonths) {
        final mapFuture = library
            .map(scope, day, next.index)
            .then<void>(
              (value) => raw = value,
              onError: (Object error) => mapError = error,
            );
        final monthsFuture = library
            .months(scope, day, next.index)
            .then<void>(
              (value) => monthRows = value,
              onError: (Object error) => monthsError = error,
            );
        await Future.wait([mapFuture, monthsFuture]);
        if (_disposed || generation != _projection) return;
        if (mapError != null) throw mapError!;
      } else {
        raw = await library.map(scope, day, next.index);
      }
      if (_disposed || generation != _projection) return;
      final newMap = await CosmosMap.fromSignal(raw!);
      if (_disposed || generation != _projection) return;
      if (newMap.length == 0) throw const FormatException('Empty projection');
      final keptNearby = _replaceMap(newMap);
      today = day;
      lens = next;
      pendingLens = null;
      if (changedDay) {
        _sessionsGeneration++;
        sessions = null;
        sessionsError = null;
        loadingSessions = false;
        monthStops = [];
      }
      final sameMonthRoute =
          routeGeneration == null ||
          (routeGeneration == _route && pathId == 'months');
      if (pathId == 'months') {
        if (sameMonthRoute && monthRows != null) {
          _monthlyProjectionRoute = null;
          loadingPanel = false;
          _commitMonths(monthRows!, preserveStep: true);
          if (stops.isNotEmpty && stop >= 0) {
            _activateStop(stop, clearPreserved: true);
          } else {
            await refreshTracks();
          }
        } else if (sameMonthRoute && monthsError != null) {
          _monthlyProjectionRoute = null;
          monthStops = [];
          stops = [];
          stop = 0;
          loadingPanel = false;
          panelError = monthsError;
          notifyListeners();
        } else {
          await openPath('months', preserveStep: true);
        }
      } else if (changedDay &&
          _mode == CosmosSidebarMode.journeys &&
          bySession &&
          _canListSessions) {
        await loadPanel();
      } else if (_resolving || _failedFocusKey != null || keptNearby) {
        notifyListeners();
      } else {
        stops = stops.where((row) => map.indexOf(row.fileId) != null).toList();
        if (stops.isEmpty) inspecting = false;
        if (stops.isNotEmpty) {
          stop = _restoreStop(
            stops,
            preserveStep: true,
            month: _selectedMonth,
            fallback: stop,
          );
          if (!inspecting && stop >= 0) {
            selected = map.indexOf(stops[stop].fileId)!;
          }
        }
        await refreshTracks();
      }
    } catch (error) {
      if (_disposed || generation != _projection) return;
      pendingLens = null;
      if (routeGeneration != null &&
          routeGeneration == _monthlyProjectionRoute) {
        _monthlyProjectionRoute = null;
      }
      if (routeGeneration != null &&
          routeGeneration == _route &&
          pathId == 'months') {
        loadingPanel = false;
      }
      _failedLens = next;
      lensError = error;
      notifyListeners();
    }
  }

  // Remap the latest selection by file ID, including clicks during the request.
  // A new projection may contain a different set of recordings.
  bool _replaceMap(CosmosMap next) {
    final nextSelection = next.indexOf(map.id(selected));
    final nextNearby = [
      for (final index in nearby)
        if (next.indexOf(map.id(index)) case final i?) i,
    ];
    final keptNearby =
        nextSelection != null &&
        stops.isEmpty &&
        !loadingTracks &&
        trackError == null &&
        nearby.isNotEmpty &&
        nextNearby.length == nearby.length;
    if (nextSelection == null) inspecting = false;
    selected = nextSelection ?? next.brightest;
    map = next;
    nearby = nextNearby;
    _matches.clear();
    return keptNearby;
  }

  /// Inspect a background star without replacing a drawn itinerary. Route
  /// markers are picked first and use [selectStop] to advance the itinerary.
  void select(int index) {
    onUserInteraction?.call();
    if (index < 0 || index >= map.length) return;
    _suppressInitialNearbyRefit = false;
    if (pathId != null && stops.isEmpty) {
      _clearPath();
      sidebar.collapseAll();
    }
    selected = index;
    inspecting = stops.isNotEmpty;
    _failedFocusKey = null;
    missing = false;
    unawaited(refreshTracks());
  }

  bool _isStopAnalyzed(CosmosStop row) => row.isAnalyzed(map);

  /// True when the stop at [index] has measured audio coordinates and can be
  /// plotted or selected on the 3D journey curve.
  bool isStopAnalyzed(int index) =>
      index >= 0 && index < stops.length && _isStopAnalyzed(stops[index]);

  /// True when the month tile at [monthIndex] has measured audio coordinates.
  bool isMonthAnalyzed(int monthIndex) =>
      monthIndex >= 0 &&
      monthIndex < monthStops.length &&
      _isStopAnalyzed(monthStops[monthIndex]);

  /// Ordered indices into [stops] that have measured audio coordinates.
  List<int> get analyzedStopIndices => [
    for (var i = 0; i < stops.length; i++)
      if (_isStopAnalyzed(stops[i])) i,
  ];

  /// Whether there is an analyzed stop before [stop].
  bool get hasPreviousStop {
    for (var i = stop - 1; i >= 0; i--) {
      if (_isStopAnalyzed(stops[i])) return true;
    }
    return false;
  }

  /// Whether there is an analyzed stop after [stop].
  bool get hasNextStop {
    if (stop < 0) return false;
    for (var i = stop + 1; i < stops.length; i++) {
      if (_isStopAnalyzed(stops[i])) return true;
    }
    return false;
  }

  /// Walk all stars with keyboard/assistive actions, including sampled-out ones.
  void move(int delta) {
    onUserInteraction?.call();
    if (stops.isNotEmpty) {
      final step = delta.sign;
      if (step == 0 || stop < 0) return;
      for (var i = stop + step; i >= 0 && i < stops.length; i += step) {
        if (_isStopAnalyzed(stops[i])) {
          selectStop(i);
          return;
        }
      }
    } else {
      select((selected + delta) % map.length);
    }
  }

  /// Choose more or less of a trait. Pressing the active direction again
  /// removes just that preference. The neutral ranking is cached as well.
  void tune(CosmosTrait? trait, {int direction = 1}) {
    if (!access.steering || map.analyzed == 0) return;
    _suppressInitialNearbyRefit = false;
    assert(direction == 1 || direction == -1);
    if (trait == null) {
      if (weights.isEmpty) return;
      weights.clear();
    } else if (weights[trait] == direction) {
      weights.remove(trait);
    } else {
      weights[trait] = direction;
    }
    // Keep the current visual pair until the new ranking is available.
    // Fitting an empty group between two results would jerk the camera.
    unawaited(refreshTracks(keepNeighbors: true));
  }

  void _remember(InternalMediaFile file) {
    _metadata.remove(file.id);
    _metadata[file.id] = file;
    while (_metadata.length > 128) {
      final active = map.id(selected);
      final neighborIds = nearby.map(map.id).toSet();
      final evict = _metadata.keys.firstWhere(
        (id) => id != active && !neighborIds.contains(id),
      );
      _metadata.remove(evict);
    }
  }

  /// Resolve a label only after hover intent has settled. A failed preview
  /// does not interrupt selection; explicitly selecting can retry the lookup.
  Future<String?> hoverTitle(int fileId) async {
    final known = title(fileId);
    if (known != null || !access.metadata || _disposed) return known;
    final generation = _metadataGeneration;
    try {
      final rows = await library.tracks([fileId]);
      if (_disposed || generation != _metadataGeneration) return null;
      for (final row in rows) {
        _remember(row);
      }
      return title(fileId);
    } catch (_) {
      return null;
    }
  }

  /// Keep the map's hover label paired with its artist, even when metadata
  /// arrives after a different star has become the selection.
  Future<String?> hoverLabel(int fileId) async {
    final name = await hoverTitle(fileId);
    final by = artist(fileId);
    return name == null || by == null || by.isEmpty ? name : '$name  $by';
  }

  /// Rebuild the small selection neighborhood only after a selection or
  /// projection change, never while rotating, zooming or laying out the map.
  Future<void> refreshTracks({bool keepNeighbors = false}) async {
    final generation = ++_selection;
    _resolving = false;
    trackError = null;
    loadingTracks = true;
    if (!keepNeighbors) nearby = [];
    try {
      if (stops.isEmpty) {
        if (access.steering && map.world(selected) != null) {
          final seed = map.id(selected);
          final traits = CosmosTrait.values.fold<int>(
            0,
            (code, trait) => 3 * code + (weights[trait] ?? 0) + 1,
          );
          final key = (seed, traits);
          var matches = _matches.remove(key);
          if (matches == null) {
            notifyListeners();
            final rows = await library.nearby(seed, [
              for (final e in weights.entries)
                CosmosSteerWeight(conceptIndex: e.key.index, weight: e.value),
            ]);
            if (_disposed || generation != _selection) return;
            matches = {
              for (final id in rows)
                if (id != seed) id,
            }.take(7).toList(growable: false);
          }
          _matches[key] = matches;
          if (_matches.length > 64) _matches.remove(_matches.keys.first);
          nearby = [
            for (final id in matches)
              if (map.indexOf(id) case final row?) row,
          ];
        }
        if (nearby.isEmpty) nearby = map.nearby(selected);
      }
      final ids = [map.id(selected), for (final i in nearby) map.id(i)];
      final missing = ids.where((id) => !_metadata.containsKey(id)).toList();
      if (missing.isNotEmpty && access.metadata) {
        notifyListeners();
        final rows = await library.tracks(missing);
        if (_disposed || generation != _selection) return;
        for (final row in rows) {
          _remember(row);
        }
      }
    } catch (error) {
      if (_disposed || generation != _selection) return;
      trackError = error;
    }
    if (_disposed || generation != _selection) return;
    loadingTracks = false;
    notifyListeners();
  }

  void _panelChanged() {
    if (_disposed) return;
    final restart = _categoryRevision != sidebar.categoryRevision;
    _categoryRevision = sidebar.categoryRevision;
    if (sidebar.mode != _mode ||
        (restart && pathId == 'date') ||
        (_openingPath && sidebar.level < 2)) {
      final hadPath = pathId != null;
      _mode = sidebar.mode;
      _clearPath();
      if (hadPath && _mode == CosmosSidebarMode.nearby) {
        unawaited(refreshTracks());
      }
    } else if (restart && stops.isNotEmpty) {
      final first = analyzedStopIndices.firstOrNull;
      if (first != null && stop != first) selectStop(first);
    }
    if (!_openingDay && !sidebar.showingHome && sidebar.level == 1) {
      _ensurePath();
    }
    notifyListeners();
  }

  /// Select a month tile in the unified Journeys list. Switches back from any
  /// active session trajectory immediately when monthly stops are cached.
  void selectMonth(int monthIndex, {bool openDetail = false}) {
    if (_disposed || monthIndex < 0 || monthIndex >= monthStops.length) return;
    if (!isMonthAnalyzed(monthIndex)) return;
    final month = monthStops[monthIndex].month;
    if (pathId == 'months' && stops.length == monthStops.length) {
      selectStop(monthIndex);
    } else {
      _route++;
      pathId = 'months';
      _openingPath = false;
      _more = null;
      _pathLabels.clear();
      _preservedMonth = null;
      _preservedStep = null;
      panelError = null;
      loadingPanel = false;
      stops = List<CosmosStop>.of(monthStops);
      _activateStop(monthIndex, clearPreserved: true);
    }
    if (openDetail && month != null) {
      sidebar.openDetail(month.yearMonth);
    }
  }

  /// Switch journey types without requesting session data when unavailable.
  void showJourneys({required bool sessions}) {
    if (_disposed ||
        _mode != CosmosSidebarMode.journeys ||
        (sessions ? !_canListSessions : !access.months)) {
      return;
    }
    if (sidebar.selectedItemId != null) sidebar.stepBack();
    _clearPath();
    if (sessions) {
      if (this.sessions == null) {
        unawaited(loadSessions().then((_) {
          if (_disposed || _mode != CosmosSidebarMode.journeys) return;
          final id = _sessionId ?? this.sessions?.firstOrNull?.sessionId;
          if (id != null) unawaited(openPath(id, preview: true));
        }));
        return;
      }
      final id = _sessionId ?? this.sessions!.firstOrNull?.sessionId;
      if (id != null) unawaited(openPath(id, preview: true));
    } else {
      unawaited(openPath('months', preview: true));
    }
    notifyListeners();
  }

  /// Load sessions concurrently for the unified Journeys sidebar without
  /// replacing an active monthly trajectory.
  Future<void> loadSessions() async {
    if (_disposed || !_canListSessions) return;
    final generation = ++_sessionsGeneration;
    sessionsError = null;
    loadingSessions = true;
    notifyListeners();
    try {
      final rows = await library.sessions(scope, today);
      if (_disposed || generation != _sessionsGeneration) return;
      sessions = rows;
      if (_sessionId != null &&
          !rows.any((row) => row.sessionId == _sessionId)) {
        _sessionId = null;
      }
    } catch (error) {
      if (_disposed || generation != _sessionsGeneration) return;
      sessionsError = error;
    }
    if (_disposed || generation != _sessionsGeneration) return;
    loadingSessions = false;
    notifyListeners();
  }

  void _ensurePath() {
    if (loadingPanel || pathId != null || panelError != null) return;
    String? id;
    if (_mode == CosmosSidebarMode.routes && access.playlists) {
      if (playlists == null) {
        unawaited(loadPanel());
        return;
      }
      id = _playlistId ?? playlists!.firstOrNull?.id.toString();
    } else if (_mode == CosmosSidebarMode.journeys) {
      if (_canListSessions && sessions == null && !loadingSessions) {
        unawaited(loadSessions());
      }
      if (access.months) {
        id = 'months';
      } else if (_canListSessions) {
        if (sessions == null) {
          unawaited(loadPanel());
          return;
        }
        id = _sessionId ?? sessions!.firstOrNull?.sessionId;
      }
    }
    if (id != null) unawaited(openPath(id, preview: true));
  }

  void _clearPath() {
    _route++;
    inspecting = false;
    stop = 0;
    pathId = null;
    _openingPath = false;
    _more = null;
    stops = [];
    _pathLabels.clear();
    _preservedMonth = null;
    _preservedStep = null;
    panelError = null;
    loadingPanel = false;
  }

  /// Open the lazy route/session browser, preserving a path on panel collapse.
  Future<void> loadPanel() async {
    final generation = ++_route;
    panelError = null;
    loadingPanel = true;
    notifyListeners();
    try {
      if (_mode == CosmosSidebarMode.routes && access.playlists) {
        final rows = await library.playlists();
        if (_disposed || generation != _route) return;
        playlists = rows;
      } else if (_mode == CosmosSidebarMode.journeys &&
          access.history &&
          access.resolve) {
        final sessionsGen = ++_sessionsGeneration;
        sessionsError = null;
        loadingSessions = false;
        final rows = await library.sessions(scope, today);
        if (_disposed ||
            generation != _route ||
            sessionsGen != _sessionsGeneration) {
          return;
        }
        sessions = rows;
        if (_sessionId != null &&
            !rows.any((row) => row.sessionId == _sessionId)) {
          _sessionId = null;
        }
        if (showingSession && pathId != null) {
          final id = pathId!;
          if (rows.any((session) => session.sessionId == id)) {
            await openPath(id, preserveStep: true);
            return;
          }
          _sessionId = null;
          _clearPath();
          sidebar.dismissDetail();
          _ensurePath();
          if (pathId == null) await refreshTracks();
          return;
        }
      }
    } catch (error) {
      if (_disposed || generation != _route) return;
      panelError = error;
      if (_mode == CosmosSidebarMode.journeys) sessionsError = error;
    }
    if (_disposed || generation != _route) return;
    loadingPanel = false;
    if (!sidebar.showingHome && sidebar.isPanelOpen) _ensurePath();
    notifyListeners();
  }

  /// Load a real playlist page, a monthly centroid path, or the chronological
  /// occurrences of a session or calendar day. Keep duplicate occurrences.
  Future<void> openPath(
    String id, {
    bool append = false,
    bool preserveStep = false,
    bool preview = false,
  }) async {
    if (!preview && !preserveStep) onUserInteraction?.call();
    if (append &&
        (_mode != CosmosSidebarMode.routes || id != pathId || !hasMore)) {
      return;
    }
    _suppressInitialNearbyRefit = false;
    final generation = ++_route;
    if (!preserveStep) {
      _preservedMonth = null;
      _preservedStep = null;
    }
    if (!append) {
      if (preserveStep && id == 'months') {
        _preservedMonth ??= _selectedMonth;
        _preservedStep ??= stop;
      } else {
        _preservedMonth = null;
        _preservedStep = null;
      }
      // Keep the visible monthly centroids until the new lens data arrives,
      // otherwise the path briefly collapses into the selected recording.
      stops = preserveStep
          ? stops.where((row) => map.indexOf(row.fileId) != null).toList()
          : [];
      if (stops.isEmpty) inspecting = false;
      _pathLabels.clear();
      _more = null;
      stop = _restoreStop(
        stops,
        preserveStep: preserveStep,
        month: _preservedMonth,
        fallback: _preservedStep ?? stop,
      );
      pathId = id;
    }
    loadingPanel = true;
    panelError = null;
    _openingPath = !preserveStep && !preview;
    // Opening either column of the regular pane is one navigation step.
    // Only a compact slot drills into the list as a separate subpage.
    if (_openingPath) sidebar.openDetail(id);
    if (_mode == CosmosSidebarMode.routes) {
      _playlistId = id;
    } else if (id != 'months' && id != 'date') {
      _sessionId = id;
    }
    notifyListeners();
    final mapped = <CosmosStop>[];
    try {
      if (_mode == CosmosSidebarMode.routes) {
        final page = await library.occurrences(int.parse(id), _more);
        if (_disposed || generation != _route) return;
        _more = page.next;
        for (final file in page.items) {
          if (map.indexOf(file.id) == null) continue;
          mapped.add(CosmosStop(file.id));
          _pathLabels[file.id] = (title: file.title, artist: file.artist);
        }
      } else if (id == 'months') {
        final rows = await library.months(scope, today, lens.index);
        if (_disposed || generation != _route) return;
        // A listening-only track can first appear after the map was loaded.
        // Refresh at most once on a miss, without restarting the journey.
        if (pendingLens == null &&
            rows.any(
              (row) => row.fileId > 0 && map.indexOf(row.fileId) == null,
            )) {
          final projection = _projection;
          final raw = await library.map(scope, today, lens.index);
          if (_disposed || generation != _route) return;
          if (projection == _projection) {
            final fresh = await CosmosMap.fromSignal(raw);
            if (_disposed || generation != _route) return;
            if (projection == _projection && fresh.length > 0) {
              _replaceMap(fresh);
            }
          }
        }
        for (final row in rows) {
          if (map.indexOf(row.fileId) != null) {
            mapped.add(CosmosStop(row.fileId, month: row));
          }
        }
      } else {
        final session = sessions?.where((s) => s.sessionId == id).firstOrNull;
        final segments = session?.segments ?? const <HistorySessionSegment>[];
        final keys = id == 'date' && date != null
            ? await library.day(scope, today, date!)
            : [for (final segment in segments) segment.trackKey];
        if (_disposed || generation != _route) return;
        final ids = await library.resolve(keys);
        if (_disposed || generation != _route) return;
        for (final segment in segments) {
          if (ids[segment.trackKey] case final fileId?) {
            _pathLabels[fileId] = (
              title: segment.title,
              artist: segment.artist,
            );
          }
        }
        for (final key in keys) {
          final fileId = ids[key];
          if (fileId != null && map.indexOf(fileId) != null) {
            mapped.add(CosmosStop(fileId));
          }
        }
        final unlabeled = mapped
            .map((s) => s.fileId)
            .where((id) => !_pathLabels.containsKey(id))
            .toSet()
            .toList();
        if (access.metadata) {
          final metadataGeneration = _metadataGeneration;
          for (var i = 0; i < unlabeled.length; i += 128) {
            final rows = await library.tracks(
              unlabeled.skip(i).take(128).toList(),
            );
            if (_disposed || generation != _route) return;
            if (metadataGeneration != _metadataGeneration) break;
            for (final file in rows) {
              _pathLabels[file.id] = (title: file.title, artist: file.artist);
            }
          }
        }
      }
      final valid = [
        for (final row in mapped)
          if (map.indexOf(row.fileId) != null) row,
      ];
      if (id == 'months') {
        monthStops = List<CosmosStop>.of(valid);
      }
      // An explicit selection while waiting clears the saved step. Resolve
      // that newer month against the incoming rows before replacing the list.
      final month = _preservedMonth ?? _selectedMonth;
      stops = append
          ? [
              for (final row in stops)
                if (map.indexOf(row.fileId) != null) row,
              ...valid,
            ]
          : valid;
      stop = _restoreStop(
        stops,
        preserveStep: preserveStep,
        month: month,
        fallback: _preservedStep ?? stop,
      );
      _preservedMonth = null;
      _preservedStep = null;
    } catch (error) {
      if (_disposed || generation != _route) return;
      panelError = error;
    }
    if (_disposed || generation != _route) return;
    loadingPanel = false;
    _openingPath = false;
    if (stops.isNotEmpty && stop >= 0) {
      _activateStop(stop, clearPreserved: panelError == null);
    } else {
      await refreshTracks();
    }
  }

  void _commitMonths(
    List<CosmosMonthlyStop> rows, {
    required bool preserveStep,
  }) {
    final valid = [
      for (final row in rows)
        if (map.indexOf(row.fileId) != null) CosmosStop(row.fileId, month: row),
    ];
    monthStops = List<CosmosStop>.of(valid);
    final month = _preservedMonth ?? _selectedMonth;
    stops = valid;
    stop = _restoreStop(
      stops,
      preserveStep: preserveStep,
      month: month,
      fallback: _preservedStep ?? stop,
    );
    _preservedMonth = null;
    _preservedStep = null;
  }

  int _restoreStop(
    List<CosmosStop> next, {
    required bool preserveStep,
    required String? month,
    required int fallback,
  }) {
    if (next.isEmpty) return 0;
    if (preserveStep && month != null) {
      final match = next.indexWhere(
        (row) => row.month?.yearMonth == month && _isStopAnalyzed(row),
      );
      if (match >= 0) return match;
    }
    final clamped = fallback.clamp(0, next.length - 1);
    if (_isStopAnalyzed(next[clamped])) return clamped;
    for (var i = clamped + 1; i < next.length; i++) {
      if (_isStopAnalyzed(next[i])) return i;
    }
    for (var i = clamped - 1; i >= 0; i--) {
      if (_isStopAnalyzed(next[i])) return i;
    }
    return -1;
  }

  /// Activate an occurrence, including repeated visits to the same track.
  void selectStop(int index) {
    onUserInteraction?.call();
    _activateStop(index, clearPreserved: true);
  }

  void _activateStop(int index, {required bool clearPreserved}) {
    if (index < 0 || index >= stops.length) return;
    if (!_isStopAnalyzed(stops[index])) return;
    final match = map.indexOf(stops[index].fileId);
    if (match == null) return;
    if (clearPreserved) {
      _preservedMonth = null;
      _preservedStep = null;
    }
    stop = index;
    inspecting = false;
    selected = match;
    _failedFocusKey = null;
    missing = false;
    unawaited(refreshTracks());
  }

  @override
  void dispose() {
    _disposed = true;
    sidebar.removeListener(_panelChanged);
    super.dispose();
  }
}
