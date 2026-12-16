import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../providers/request_capabilities.dart';

/// Shared async loading lifecycle for History screens that depend on
/// [HistoryScopeProvider] and a library-owned [RequestCapability].
///
/// Automatically reloads when the active period scope (when
/// [reloadsOnScopeChange] is `true`), library generation, or capability
/// availability changes, skipping background reloads while covered by another
/// route and discarding stale or post-dispose responses.
mixin HistoryScopedLoaderMixin<TPage extends StatefulWidget, TData>
    on State<TPage> {
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isRequestAvailable = true;
  bool _lastCanLoad = true;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  TData? _data;
  bool _isLoading = true;
  Object? _loadError;

  HistoryPeriodScope? get activeScope => _activeScope;
  int? get activeLibraryGeneration => _activeLibraryGeneration;
  bool get isRequestAvailable => _isRequestAvailable;
  bool get isLoading => _isLoading;
  Object? get loadError => _loadError;
  TData? get data => _data;

  /// Selects the library request capability required by this screen.
  RequestCapability selectCapability(RequestCapabilities capabilities);

  /// Fetches the screen data for [scope].
  Future<TData> loadHistoryData(HistoryPeriodScope scope);

  /// Whether changing [HistoryScopeProvider.scope] triggers a reload.
  ///
  /// Screens like Timeline or Cosmos can override this to `false` so they still
  /// reload on library switches and capability transitions without refetching
  /// on unrelated period changes.
  bool get reloadsOnScopeChange => true;

  /// Whether this screen currently has valid inputs to execute
  /// [loadHistoryData]. When `false`, data, error, and loading state are
  /// cleared without invoking [loadHistoryData].
  bool get canLoadHistoryData => true;

  /// Optional hook invoked inside `setState` when [data] finishes loading.
  void onDataLoaded(TData data) {}

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (ModalRoute.of(context)?.isCurrent == false) return;

    final scopeProvider = context.watch<HistoryScopeProvider>();
    final available = libraryRequestAvailable(
      context,
      selectCapability,
      listen: true,
    );
    final canLoad = canLoadHistoryData;

    final scopeChanged =
        reloadsOnScopeChange && _activeScope != scopeProvider.scope;
    final libraryChanged =
        _activeLibraryGeneration != scopeProvider.libraryGeneration;
    final availabilityChanged = _isRequestAvailable != available;
    final canLoadChanged = _lastCanLoad != canLoad;

    if (!_hasInitialized ||
        scopeChanged ||
        libraryChanged ||
        availabilityChanged ||
        canLoadChanged) {
      _hasInitialized = true;
      _activeScope = scopeProvider.scope;
      _activeLibraryGeneration = scopeProvider.libraryGeneration;
      _isRequestAvailable = available;
      _lastCanLoad = canLoad;

      if (!available || !canLoad) {
        _requestGeneration++;
        _data = null;
        _isLoading = false;
        _loadError = null;
      } else {
        _startLoad(scopeProvider.scope, notify: false);
      }
    }
  }

  void _startLoad(HistoryPeriodScope scope, {required bool notify}) {
    final generation = ++_requestGeneration;
    if (notify) {
      setState(() {
        _data = null;
        _isLoading = true;
        _loadError = null;
      });
    } else {
      _data = null;
      _isLoading = true;
      _loadError = null;
    }
    unawaited(_executeLoad(scope, generation));
  }

  Future<void> _executeLoad(HistoryPeriodScope scope, int generation) async {
    try {
      final result = await loadHistoryData(scope);
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _data = result;
        _isLoading = false;
        _loadError = null;
        onDataLoaded(result);
      });
    } catch (error) {
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _data = null;
        _isLoading = false;
        _loadError = error;
      });
    }
  }

  /// Reloads data for the active scope when the request capability is
  /// currently available and [canLoadHistoryData] is `true`.
  @protected
  void reloadHistoryData({bool notify = true}) {
    if (!_isRequestAvailable || !canLoadHistoryData) return;
    final scope = _activeScope ?? context.read<HistoryScopeProvider>().scope;
    _startLoad(scope, notify: notify);
  }

  /// Retries loading data for the active scope when the request capability is
  /// currently available.
  void retryHistoryLoad() => reloadHistoryData(notify: true);
}
