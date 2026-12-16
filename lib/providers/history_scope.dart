import 'dart:async';

import 'package:flutter/foundation.dart';

import '../bindings/bindings.dart';
import '../utils/api/history/history_api.dart';

/// Formats a local [DateTime] as `YYYY-MM-DD`.
String formatLocalDate(DateTime date) {
  final year = date.year.toString().padLeft(4, '0');
  final month = date.month.toString().padLeft(2, '0');
  final day = date.day.toString().padLeft(2, '0');
  return '$year-$month-$day';
}

/// Formats the Monday of the ISO week containing [date] as `YYYY-MM-DD`.
String formatIsoWeekStart(DateTime date) {
  final offsetFromMonday = date.weekday - DateTime.monday;
  final monday = DateTime(date.year, date.month, date.day - offsetFromMonday);
  return formatLocalDate(monday);
}

/// Manages the active playback history period scope, transient deep-page
/// selections, and cached jump-list metadata.
class HistoryScopeProvider extends ChangeNotifier {
  HistoryScopeProvider({
    HistoryPeriodScope? initialScope,
    String? initialLibraryRecordId,
  }) : _scope =
           initialScope ?? HistoryPeriodScopeYear(year: DateTime.now().year),
       _activeYear = _yearFromScope(initialScope) ?? DateTime.now().year,
       _lastLibraryRecordId = initialLibraryRecordId;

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

  HistoryPeriodScope get scope => _scope;
  int get activeYear => _activeYear;
  int get libraryGeneration => _generation;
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
    if (!force && _jumpList != null) {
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
      final response = await fetchHistoryJumpList();
      if (_disposed ||
          generation != _generation ||
          jumpListGen != _jumpListGeneration) {
        return null;
      }
      _jumpList = response;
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

  void _resetStateForLibraryChange() {
    _generation++;
    _jumpListGeneration++;
    final currentYear = DateTime.now().year;
    _scope = HistoryPeriodScopeYear(year: currentYear);
    _activeYear = currentYear;
    _selectedCalendarDate = null;
    _selectedClockHour = null;
    _jumpList = null;
    _isJumpListLoading = false;
    _jumpListError = null;
    _jumpListFuture = null;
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
    super.dispose();
  }
}
