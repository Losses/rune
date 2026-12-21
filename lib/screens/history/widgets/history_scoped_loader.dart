import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../providers/request_capabilities.dart';

/// A History play action resolves tracks in the open library, then reads and
/// replaces the active renderer's queue. The two can have different grants.
bool historyPlaybackAvailable(BuildContext context) {
  final renderer = requestCapabilitiesOf(context)?.snapshot;
  return libraryRequestAvailable(
        context,
        (p) => p.fetchMediaFileByIdsRequest,
        listen: true,
      ) &&
      libraryRequestAvailable(
        context,
        (p) => p.resolveMixQueryRequest,
        listen: true,
      ) &&
      (renderer == null ||
          (renderer.playlistRevisionRequest is RequestCapabilityAvailable &&
              renderer.loadResolvedItemsRequest is RequestCapabilityAvailable));
}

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
  int? _activeHistoryRevision;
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

  /// Refresh visible results in place on a committed history change. Composite
  /// views may coordinate their own refresh after the parent request finishes.
  bool get reloadsOnHistoryChange => true;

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

    final reset =
        !_hasInitialized ||
        scopeChanged ||
        libraryChanged ||
        availabilityChanged ||
        canLoadChanged;
    final historyChanged =
        reloadsOnHistoryChange &&
        _activeHistoryRevision != scopeProvider.historyRevision;
    if (reset || historyChanged) {
      _hasInitialized = true;
      _activeScope = scopeProvider.scope;
      _activeLibraryGeneration = scopeProvider.libraryGeneration;
      _activeHistoryRevision = scopeProvider.historyRevision;
      _isRequestAvailable = available;
      _lastCanLoad = canLoad;

      if (!available || !canLoad) {
        _requestGeneration++;
        _data = null;
        _isLoading = false;
        _loadError = null;
      } else {
        _startLoad(scopeProvider.scope, notify: false, retainData: !reset);
      }
    }
  }

  void _startLoad(
    HistoryPeriodScope scope, {
    required bool notify,
    bool retainData = false,
  }) {
    final generation = ++_requestGeneration;
    void begin() {
      if (!retainData) _data = null;
      _isLoading = true;
      _loadError = null;
    }

    if (notify) {
      setState(begin);
    } else {
      begin();
    }
    unawaited(_executeLoad(scope, generation));
  }

  Future<void> _executeLoad(HistoryPeriodScope scope, int generation) async {
    try {
      final result = await Future.sync(() => loadHistoryData(scope));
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
        _isLoading = false;
        _loadError = error;
      });
    }
  }

  /// Reloads data for the active scope when the request capability is
  /// currently available and [canLoadHistoryData] is `true`.
  /// Manual refreshes may keep the current view mounted. Changes to the
  /// library, scope or capability always clear the previous data.
  @protected
  void reloadHistoryData({bool notify = true, bool retainData = false}) {
    if (!_isRequestAvailable || !canLoadHistoryData) return;
    final scope = _activeScope ?? context.read<HistoryScopeProvider>().scope;
    _startLoad(scope, notify: notify, retainData: retainData);
  }

  /// Retries loading data for the active scope when the request capability is
  /// currently available.
  void retryHistoryLoad({bool retainData = false}) =>
      reloadHistoryData(notify: true, retainData: retainData);
}
