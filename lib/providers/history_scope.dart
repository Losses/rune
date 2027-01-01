import 'dart:async';

import 'package:clock/clock.dart';
import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/widgets.dart';

import '../bindings/bindings.dart';
import '../screens/history/cosmos/cosmos_camera.dart';
import '../screens/history/cosmos/cosmos_map.dart';
import '../utils/api/history/history_api.dart';
import '../utils/history/history_formatters.dart';

export '../utils/history/history_formatters.dart'
    show formatLocalDate, formatIsoWeekStart;

/// Persistent Cosmos exploration and camera state surviving route push/pop
/// and parent/child switches within the same library, scope, and day.
class CosmosSessionState {
  CosmosSessionState({
    this.cameraState,
    this.selectedFileId,
    this.selectedTrackKey,
    this.lens,
    this.pathId,
    this.stop = 0,
    this.sidebarOpen = false,
    this.sidebarModeName,
    this.sidebarShowingHome = true,
    this.sidebarSelectedItemId,
  });

  CosmosSavedCameraState? cameraState;
  int? selectedFileId;
  String? selectedTrackKey;
  CosmosLens? lens;
  String? pathId;
  int stop;
  bool sidebarOpen;
  String? sidebarModeName;
  bool sidebarShowingHome;
  String? sidebarSelectedItemId;
}

/// Manages the active playback history period scope, transient deep-page
/// selections, and cached jump-list metadata.
class HistoryScopeProvider extends ChangeNotifier with WidgetsBindingObserver {
  HistoryScopeProvider({
    HistoryPeriodScope? initialScope,
    String? initialLibraryRecordId,
    Stream<String>? historyChanges,
    Future<HistoryJumpListResponse> Function()? loadJumpList,
  }) : _lastLibraryRecordId = initialLibraryRecordId {
    final now = _clock.now();
    _day = formatLocalDate(now);
    _activeYear = _yearFromScope(initialScope) ?? now.year;
    _scope = initialScope ?? HistoryPeriodScopeYear(year: _activeYear);
    _followsWeek = _isCurrentWeek(_scope);
    _fetchJumpList =
        loadJumpList ??
        () => fetchHistoryJumpList(todayLocalDate: todayLocalDate);
    _historyChanges = historyChanges?.listen(_historyChanged);
  }

  final _clock = clock;
  late String _day;
  late bool _followsWeek;
  Timer? _midnight;
  late final StreamSubscription<String>? _historyChanges;
  late final Future<HistoryJumpListResponse> Function() _fetchJumpList;
  int _historyRevision = 0;
  int? _jumpListRevision;
  late HistoryPeriodScope _scope;
  late int _activeYear;
  String? _selectedCalendarDate;
  int? _selectedClockHour;
  HistoryJumpListResponse? _jumpList;
  bool _isJumpListLoading = false;
  Object? _jumpListError;
  Future<HistoryJumpListResponse?>? _jumpListFuture;
  int _generation = 0;
  int _jumpListGeneration = 0;
  String? _lastLibraryRecordId;
  bool _disposed = false;

  // The pivot and page are siblings in RuneStack. Keep this short-lived
  // layout signal independent of period changes and expensive data loaders.
  final _cosmosPane = ValueNotifier<({double right, bool overlay})?>(null);
  Object? _paneOwner;

  // Lightweight preview cache so HistoryCosmosPage renders real stars on
  // frame 0 during a Hero transition without flashing an empty backdrop.
  CosmosInitResponse? _cosmosPreviewCache;
  HistoryPeriodScope? _cosmosPreviewScope;
  String? _cosmosPreviewDay;
  CosmosMap? _cosmosMapCache;
  HistoryPeriodScope? _cosmosMapScope;
  String? _cosmosMapDay;
  CosmosSessionState? _cosmosSessionState;
  HistoryPeriodScope? _cosmosSessionScope;
  String? _cosmosSessionDay;

  /// Returns the persisted Cosmos session state when it matches the active
  /// library generation, [scope], and [todayLocalDate].
  CosmosSessionState? savedCosmosSession(
    HistoryPeriodScope scope,
    String todayLocalDate, {
    int? generation,
  }) {
    if (_disposed) return null;
    if (generation != null && generation != _generation) return null;
    if (_cosmosSessionScope == scope && _cosmosSessionDay == todayLocalDate) {
      return _cosmosSessionState;
    }
    return null;
  }

  /// Stores or updates the persisted Cosmos session state for [scope] and
  /// [todayLocalDate] when [generation] matches the active library generation.
  void saveCosmosSession(
    HistoryPeriodScope scope,
    String todayLocalDate,
    CosmosSessionState state, {
    required int generation,
  }) {
    if (_disposed || generation != _generation) return;
    _cosmosSessionScope = scope;
    _cosmosSessionDay = todayLocalDate;
    _cosmosSessionState = state;
  }

  /// Returns the cached Cosmos preview response when it matches the active
  /// library generation, [scope], and [todayLocalDate].
  CosmosInitResponse? cachedCosmosPreview(
    HistoryPeriodScope scope,
    String todayLocalDate,
  ) {
    if (_disposed) return null;
    if (_cosmosPreviewScope == scope && _cosmosPreviewDay == todayLocalDate) {
      return _cosmosPreviewCache;
    }
    return null;
  }

  /// Stores the latest Cosmos response for instant frame-0 Hero rendering.
  void cacheCosmosPreview(
    HistoryPeriodScope scope,
    String todayLocalDate,
    CosmosInitResponse response,
  ) {
    if (_disposed) return;
    _cosmosPreviewScope = scope;
    _cosmosPreviewDay = todayLocalDate;
    _cosmosPreviewCache = response;
  }

  /// Returns the cached full [CosmosMap] when it matches the active library
  /// generation, [scope], and [todayLocalDate].
  CosmosMap? cachedCosmosMap(
    HistoryPeriodScope scope,
    String todayLocalDate,
  ) {
    if (_disposed) return null;
    if (_cosmosMapScope == scope && _cosmosMapDay == todayLocalDate) {
      return _cosmosMapCache;
    }
    return null;
  }

  /// Stores the decoded full [CosmosMap] for instant frame-0 camera framing.
  void cacheCosmosMap(
    HistoryPeriodScope scope,
    String todayLocalDate,
    CosmosMap map,
  ) {
    if (_disposed) return;
    _cosmosMapScope = scope;
    _cosmosMapDay = todayLocalDate;
    _cosmosMapCache = map;
  }

  /// Right clearance for the Cosmos pivot, or null off the map.
  ValueListenable<({double right, bool overlay})?> get cosmosPane =>
      _cosmosPane;

  /// A departing page cannot erase a newer page's inset during navigation.
  void reportCosmosPane(Object owner, {double? right, bool overlay = false}) {
    if (_disposed || (right == null && _paneOwner != owner)) return;
    _paneOwner = right == null ? null : owner;
    _cosmosPane.value = right == null ? null : (right: right, overlay: overlay);
  }

  HistoryPeriodScope get scope => _scope;
  int get activeYear => _activeYear;
  int get libraryGeneration => _generation;

  /// Advances on committed writes and local date changes so visible reports
  /// refresh their current and comparison ranges even without a new play.
  int get historyRevision => _historyRevision;

  String? get selectedCalendarDate => _selectedCalendarDate;
  int? get selectedClockHour => _selectedClockHour;
  HistoryJumpListResponse? get jumpList => _jumpList;
  bool get isJumpListLoading => _isJumpListLoading;
  Object? get jumpListError => _jumpListError;

  /// Current local date formatted as `YYYY-MM-DD`.
  String get todayLocalDate => _day;

  bool _isCurrentWeek(HistoryPeriodScope scope) =>
      scope is HistoryPeriodScopeWeek &&
      scope.isoWeekStart == formatIsoWeekStart(_clock.now());

  @override
  void addListener(VoidCallback listener) {
    if (!hasListeners) {
      WidgetsBinding.instance.addObserver(this);
      _syncDay();
    }
    super.addListener(listener);
  }

  @override
  void removeListener(VoidCallback listener) {
    super.removeListener(listener);
    if (!hasListeners) _stopCalendar();
  }

  void _stopCalendar() {
    if (_midnight == null) return;
    _midnight!.cancel();
    _midnight = null;
    WidgetsBinding.instance.removeObserver(this);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed && hasListeners) _syncDay();
  }

  void _syncDay() {
    final now = _clock.now();
    // Recompute the local boundary on resume and after every midnight.
    // Calendar days can be 23 or 25 hours across DST changes.
    _midnight?.cancel();
    final next = DateTime(now.year, now.month, now.day + 1);
    _midnight = Timer(next.difference(now), _syncDay);
    final day = formatLocalDate(now);
    if (_day == day) return;
    final monday = formatIsoWeekStart(now);
    if (!isDateInIsoWeekUtc(_day, monday)) {
      if (_followsWeek) {
        _scope = HistoryPeriodScopeWeek(isoWeekStart: monday);
        _selectedCalendarDate = null;
        _selectedClockHour = null;
      }
      // Keep month tiles mounted but never show last week's play count.
      _jumpList = _jumpList?.copyWith(thisWeekPlays: () => null);
    }
    _day = day;
    _historyRevision++;
    _invalidateJumpListRequest();
    notifyListeners();
  }

  void setScope(HistoryPeriodScope scope) {
    if (_disposed) return;
    final nextActiveYear = _yearFromScope(scope) ?? _activeYear;
    final changed =
        _scope != scope ||
        _activeYear != nextActiveYear ||
        _selectedCalendarDate != null ||
        _selectedClockHour != null;
    if (!changed) return;

    _scope = scope;
    _followsWeek = _isCurrentWeek(scope);
    _activeYear = nextActiveYear;
    _selectedCalendarDate = null;
    _selectedClockHour = null;
    notifyListeners();
  }

  void setActiveYear(int year) {
    if (_disposed) return;
    if (_activeYear == year) return;
    _activeYear = year;
    notifyListeners();
  }

  void setSelectedCalendarDate(String? date) {
    if (_disposed) return;
    if (_selectedCalendarDate == date) return;
    _selectedCalendarDate = date;
    notifyListeners();
  }

  void setSelectedClockHour(int? hour) {
    if (_disposed) return;
    if (_selectedClockHour == hour) return;
    _selectedClockHour = hour;
    notifyListeners();
  }

  Future<HistoryJumpListResponse?> ensureJumpListLoaded({bool force = false}) {
    if (_disposed) return Future<HistoryJumpListResponse?>.value(null);
    if (!force && _jumpListRevision == _historyRevision && _jumpList != null) {
      return Future.value(_jumpList);
    }
    if (!force && _jumpListFuture != null) {
      return _jumpListFuture!;
    }

    final generation = _generation;
    final jumpListGen = ++_jumpListGeneration;
    _isJumpListLoading = true;
    _jumpListError = null;
    notifyListeners();

    final future = _loadJumpList(generation, jumpListGen);
    _jumpListFuture = future;
    return future;
  }

  Future<HistoryJumpListResponse?> _loadJumpList(
    int generation,
    int jumpListGen,
  ) async {
    try {
      final response = await Future.sync(_fetchJumpList);
      if (_disposed ||
          generation != _generation ||
          jumpListGen != _jumpListGeneration) {
        return null;
      }
      _jumpList = response;
      _jumpListRevision = _historyRevision;
      _jumpListError = null;
      _isJumpListLoading = false;
      _jumpListFuture = null;
      notifyListeners();
      return response;
    } catch (error) {
      if (_disposed ||
          generation != _generation ||
          jumpListGen != _jumpListGeneration) {
        return null;
      }
      _jumpListError = error;
      _isJumpListLoading = false;
      _jumpListFuture = null;
      notifyListeners();
      return null;
    }
  }

  void syncLibraryRecordId(String? recordId) {
    if (recordId == _lastLibraryRecordId) return;
    _lastLibraryRecordId = recordId;
    _resetStateForLibraryChange();
    scheduleMicrotask(() {
      if (!_disposed) notifyListeners();
    });
  }

  void _historyChanged(String recordId) {
    if (_disposed || recordId != _lastLibraryRecordId) return;
    _historyRevision++;
    // Leave the visible menu mounted, including the focused month. Its next
    // read must use a fresh request even if a previous one is still in flight.
    _invalidateJumpListRequest();
    notifyListeners();
  }

  void _invalidateJumpListRequest() {
    _jumpListGeneration++;
    _isJumpListLoading = false;
    _jumpListError = null;
    _jumpListFuture = null;
  }

  void _resetStateForLibraryChange() {
    _generation++;
    _invalidateJumpListRequest();
    final currentYear = _clock.now().year;
    _scope = HistoryPeriodScopeYear(year: currentYear);
    _followsWeek = false;
    _activeYear = currentYear;
    _selectedCalendarDate = null;
    _selectedClockHour = null;
    _jumpList = null;
    _jumpListRevision = null;
    _cosmosPreviewCache = null;
    _cosmosPreviewScope = null;
    _cosmosPreviewDay = null;
    _cosmosMapCache = null;
    _cosmosMapScope = null;
    _cosmosMapDay = null;
    _cosmosSessionState = null;
    _cosmosSessionScope = null;
    _cosmosSessionDay = null;
  }

  void resetForLibraryChange() {
    if (_disposed) return;
    _resetStateForLibraryChange();
    notifyListeners();
  }

  static int? _yearFromScope(HistoryPeriodScope? scope) {
    return switch (scope) {
      HistoryPeriodScopeYear(:final year) => year,
      HistoryPeriodScopeMonth(:final year) => year,
      _ => null,
    };
  }

  @override
  void dispose() {
    _disposed = true;
    _stopCalendar();
    _cosmosPane.dispose();
    unawaited(_historyChanges?.cancel());
    super.dispose();
  }
}
