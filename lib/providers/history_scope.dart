import 'dart:async';

import 'package:flutter/foundation.dart';

import '../bindings/bindings.dart';
import '../utils/api/history/history_api.dart';
import '../utils/history/history_formatters.dart';

export '../utils/history/history_formatters.dart'
    show formatLocalDate, formatIsoWeekStart;

/// Manages the active playback history period scope, transient deep-page
/// selections, and cached jump-list metadata.
class HistoryScopeProvider extends ChangeNotifier {
  HistoryScopeProvider({
    HistoryPeriodScope? initialScope,
    String? initialLibraryRecordId,
    Stream<String>? historyChanges,
    Future<HistoryJumpListResponse> Function() loadJumpList =
        fetchHistoryJumpList,
  }) : _fetchJumpList = loadJumpList,
       _scope =
           initialScope ?? HistoryPeriodScopeYear(year: DateTime.now().year),
       _activeYear = _yearFromScope(initialScope) ?? DateTime.now().year,
       _lastLibraryRecordId = initialLibraryRecordId {
    _historyChanges = historyChanges?.listen(_historyChanged);
  }

  late final StreamSubscription<String>? _historyChanges;
  final Future<HistoryJumpListResponse> Function() _fetchJumpList;
  int _historyRevision = 0;
  int? _jumpListRevision;
  HistoryPeriodScope _scope;
  int _activeYear;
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

  /// Advances on committed writes to the current library. Unlike a library
  /// switch this does not invalidate selections, focus or navigation state.
  int get historyRevision => _historyRevision;

  String? get selectedCalendarDate => _selectedCalendarDate;
  int? get selectedClockHour => _selectedClockHour;
  HistoryJumpListResponse? get jumpList => _jumpList;
  bool get isJumpListLoading => _isJumpListLoading;
  Object? get jumpListError => _jumpListError;

  /// Current local date formatted as `YYYY-MM-DD`.
  String get todayLocalDate => formatLocalDate(DateTime.now());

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
      final response = await _fetchJumpList();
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
    final currentYear = DateTime.now().year;
    _scope = HistoryPeriodScopeYear(year: currentYear);
    _activeYear = currentYear;
    _selectedCalendarDate = null;
    _selectedClockHour = null;
    _jumpList = null;
    _jumpListRevision = null;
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
    _cosmosPane.dispose();
    unawaited(_historyChanges?.cancel());
    super.dispose();
  }
}
