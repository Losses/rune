import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../utils/router/navigation.dart';
import '../screens/collection/utils/collection_data_provider.dart';
import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';
import '../constants/configurations.dart';
import '../constants/settings_manager.dart';
import '../utils/api/request_failure.dart';
import '../utils/api/call_id.dart';
import '../utils/api/library_registry.dart' as library_api;

enum TaskStatus { working, finished, cancelled, failed }

class _PendingLibraryTaskCall {
  _PendingLibraryTaskCall({
    required this.recordId,
    required this.task,
    required this.fromButton,
    this.dispatched = false,
  });

  final String recordId;
  final LibraryTaskKind task;
  final bool fromButton;
  bool dispatched;
  bool cancelled = false;
}

class AnalyzeTaskProgress {
  final String recordId;
  int progress;
  int total;
  TaskStatus status;
  bool isInitializeTask;
  String? error;
  RequestFailure? failure;
  AnalysisFailure? analysisFailure;

  AnalyzeTaskProgress({
    required this.recordId,
    this.progress = 0,
    this.total = 0,
    this.status = TaskStatus.working,
    this.isInitializeTask = false,
  });

  String? errorMessage(AppLocalizations labels) => switch (analysisFailure) {
    AnalysisFailure.analysisFailed => labels.analysisFailed,
    AnalysisFailure.recommendationSyncFailed =>
      labels.analysisRecommendationSyncFailed,
    AnalysisFailure.workerFailed => labels.analysisWorkerFailed,
    null => error,
  };

  @override
  String toString() {
    return 'AnalyzeTaskProgress(recordId: $recordId, progress: $progress, total: $total, status: $status, initialize: $isInitializeTask)';
  }
}

class ScanTaskProgress {
  final String recordId;
  int progress;
  int total;
  ScanTaskPhase phase;
  TaskStatus status;
  bool initialize;
  String? error;
  RequestFailure? failure;
  ScanFailure? scanFailure;

  ScanTaskProgress({
    required this.recordId,
    this.progress = 0,
    this.total = 0,
    this.phase = ScanTaskPhase.indexFiles,
    this.status = TaskStatus.working,
    this.initialize = false,
  });

  String? errorMessage(AppLocalizations labels) =>
      scanFailure == ScanFailure.documentFolderUnavailable
      ? labels.documentFolderUnavailable
      : error;

  @override
  String toString() {
    return 'ScanTaskProgress(recordId: $recordId, progress: $progress, total: $total, status: $status, initialize: $initialize)';
  }
}

class DeduplicateTaskProgress {
  final String recordId;
  int progress;
  int total;
  TaskStatus status;
  String? error;
  RequestFailure? failure;
  DeduplicationFailure? deduplicationFailure;

  DeduplicateTaskProgress({
    required this.recordId,
    this.progress = 0,
    this.total = 0,
    this.status = TaskStatus.working,
  });

  String? errorMessage(AppLocalizations labels) =>
      switch (deduplicationFailure) {
        DeduplicationFailure.fingerprintingFailed =>
          labels.deduplicationFingerprintingFailed,
        DeduplicationFailure.comparisonFailed =>
          labels.deduplicationComparisonFailed,
        DeduplicationFailure.markingDuplicatesFailed =>
          labels.deduplicationMarkingDuplicatesFailed,
        DeduplicationFailure.workerFailed => labels.deduplicationWorkerFailed,
        null => error,
      };

  @override
  String toString() {
    return 'DeduplicateTaskProgress(recordId: $recordId, progress: $progress, total: $total, status: $status)';
  }
}

/// The initial metadata sync of a freshly added remote replica, tracked from
/// the moment its record is opened until the peer's first pass has landed.
class PeerInitialSyncProgress {
  final String recordId;
  final String libraryId;
  final String ownerFingerprint;
  TaskStatus status;
  bool retrying;

  PeerInitialSyncProgress({
    required this.recordId,
    required this.libraryId,
    required this.ownerFingerprint,
    this.status = TaskStatus.working,
    this.retrying = false,
  });

  @override
  String toString() {
    return 'PeerInitialSyncProgress(recordId: $recordId, libraryId: $libraryId, status: $status, retrying: $retrying)';
  }
}

/// What the hub last reported about the metadata sync of one replica library,
/// keyed by the library's id.
class _PeerSyncStatus {
  _PeerSyncStatus(this.ownerFingerprint, this.retrying);

  String ownerFingerprint;
  bool retrying;
}

/// Measured work of a running replica metadata sync pass: [applied] candidates
/// reconciled so far, and the exact [total] of the snapshot being reconciled
/// when the hub knows it. A null [total] means the pass has no trustworthy
/// denominator yet, so only the real count can be shown.
class PeerSyncProgress {
  const PeerSyncProgress({required this.applied, this.total});

  final int applied;
  final int? total;

  /// The measured fraction, or null when no trustworthy total is known.
  double? get fraction {
    final total = this.total;
    if (total == null || total <= 0) return null;
    return (applied / total).clamp(0.0, 1.0);
  }
}

class LibraryManagerProvider with ChangeNotifier {
  final Map<String, AnalyzeTaskProgress> _analyzeTasks = {};
  final Map<String, ScanTaskProgress> _scanTasks = {};
  final Map<String, DeduplicateTaskProgress> _deduplicateTasks = {};

  StreamSubscription? _libraryContentSubscription;
  StreamSubscription? _libraryTaskSubscription;
  StreamSubscription? _requestFailureSubscription;
  StreamSubscription? _peerMetadataSubscription;
  StreamSubscription? _peerMetadataProgressSubscription;
  StreamSubscription? _appleMusicSyncProgressSubscription;
  final StreamController<RequestFailure> _failureFeedback =
      StreamController<RequestFailure>.broadcast();

  final Map<String, Completer<TaskStatus>> _scanCompleters = {};
  final Map<String, Completer<void>> _analyzeCompleters = {};
  final Map<String, Completer<void>> _deduplicateCompleters = {};
  final Map<(String, LibraryTaskKind), String> _taskRunIds = {};
  final Map<(String, LibraryTaskKind), int> _taskGenerations = {};
  int _nextClearedRunSequence = 0;
  final Map<String, bool> _analysisInitializeIntent = {};
  final Map<String, bool> _scanInitializeUsesLibraryNavigator = {};
  final Map<String, bool> _peerSyncInitializeUsesLibraryNavigator = {};
  final Map<int, _PendingLibraryTaskCall> _pendingTaskCalls = {};
  final Map<String, Future<ShareSyncFailure?>> _shareSyncs = {};
  final Map<String, Future<SyncAppleMusicLibraryResponse>> _appleMusicSyncs =
      {};
  final Map<String, Future<void>> _appleMusicSyncFlows = {};
  final Map<String, double> _appleMusicSyncProgress = {};
  final Map<String, bool> _appleMusicSyncMixesSaving = {};
  final Map<String, ({bool chosen, bool? recorded})>
  _appleMusicSyncMixesChosen = {};
  final Map<String, _PeerSyncStatus> _peerSyncStatuses = {};
  final Map<String, PeerSyncProgress> _peerSyncProgresses = {};
  PeerInitialSyncProgress? _initialPeerSync;
  final Map<String, Completer<TaskStatus>> _peerSyncCompleters = {};
  bool _disposed = false;

  final void Function(ScanAudioLibraryRequest)? _sendScanRequest;
  final void Function(AnalyzeAudioLibraryRequest)? _sendAnalyzeRequest;
  final void Function(DeduplicateAudioLibraryRequest)? _sendDeduplicateRequest;
  final void Function(CancelTaskRequest)? _dispatchCancelRequest;
  final Future<String?> Function(String key)? _readSetting;
  final void Function(String)? _navigate;
  final Future<ShareSyncFailure?> Function(String libraryId) _syncShareLibrary;
  final Future<SyncAppleMusicLibraryResponse> Function(String libraryId)
  _syncAppleMusicLibrary;
  final Future<void> Function(String libraryId, bool enabled)
  _setAppleMusicSyncMixes;
  final Stream<LibraryTaskStateChanged> _libraryTaskStates;
  final Stream<CancelTaskResponse> _cancelTaskResponses;
  final Stream<RequestFailedResponse> _requestFailures;
  final Stream<LibraryContentChanged> _libraryContentChanges;
  final Stream<PeerMetadataSyncStatusUpdated> _peerMetadataStatuses;
  final Stream<PeerMetadataSyncProgressUpdated> _peerMetadataProgresses;
  final Stream<AppleMusicSyncProgressUpdated> _appleMusicSyncProgresses;

  LibraryManagerProvider({
    void Function(ScanAudioLibraryRequest)? sendScanRequest,
    void Function(AnalyzeAudioLibraryRequest)? sendAnalyzeRequest,
    void Function(DeduplicateAudioLibraryRequest)? sendDeduplicateRequest,
    void Function(CancelTaskRequest)? dispatchCancelRequest,
    Future<String?> Function(String key)? readSetting,
    void Function(String)? navigate,
    Future<ShareSyncFailure?> Function(String libraryId)? syncShareLibrary,
    Future<SyncAppleMusicLibraryResponse> Function(String libraryId)?
    syncAppleMusicLibrary,
    Future<void> Function(String libraryId, bool enabled)?
    setAppleMusicSyncMixes,
    Stream<LibraryTaskStateChanged>? libraryTaskStates,
    Stream<CancelTaskResponse>? cancelTaskResponses,
    Stream<RequestFailedResponse>? requestFailures,
    Stream<LibraryContentChanged>? libraryContentChanges,
    Stream<PeerMetadataSyncStatusUpdated>? peerMetadataStatuses,
    Stream<PeerMetadataSyncProgressUpdated>? peerMetadataProgresses,
    Stream<AppleMusicSyncProgressUpdated>? appleMusicSyncProgresses,
  }) : _sendScanRequest = sendScanRequest,
       _sendAnalyzeRequest = sendAnalyzeRequest,
       _sendDeduplicateRequest = sendDeduplicateRequest,
       _dispatchCancelRequest = dispatchCancelRequest,
       _readSetting = readSetting,
       _navigate = navigate,
       _syncShareLibrary = syncShareLibrary ?? library_api.syncShareLibrary,
       _syncAppleMusicLibrary =
           syncAppleMusicLibrary ?? library_api.syncAppleMusicLibrary,
       _setAppleMusicSyncMixes =
           setAppleMusicSyncMixes ?? library_api.setAppleMusicSyncMixes,
       _libraryTaskStates =
           libraryTaskStates ??
           LibraryTaskStateChanged.rustSignalStream.map(
             (event) => event.message,
           ),
       _cancelTaskResponses =
           cancelTaskResponses ??
           CancelTaskResponse.rustSignalStream.map((event) => event.message),
       _requestFailures =
           requestFailures ??
           RequestFailedResponse.rustSignalStream.map((event) => event.message),
       _libraryContentChanges =
           libraryContentChanges ??
           LibraryContentChanged.rustSignalStream.map((event) => event.message),
       _peerMetadataStatuses =
           peerMetadataStatuses ??
           PeerMetadataSyncStatusUpdated.rustSignalStream.map(
             (event) => event.message,
           ),
       _peerMetadataProgresses =
           peerMetadataProgresses ??
           PeerMetadataSyncProgressUpdated.rustSignalStream.map(
             (event) => event.message,
           ),
       _appleMusicSyncProgresses =
           appleMusicSyncProgresses ??
           AppleMusicSyncProgressUpdated.rustSignalStream.map(
             (event) => event.message,
           ) {
    initListeners();
  }

  void initListeners() {
    _libraryContentSubscription = _libraryContentChanges.listen((_) {
      CollectionCache().clearAll();
      // Content landing is the first metadata pass of a tracked replica
      // having arrived.
      _completeInitialPeerSync(TaskStatus.finished);
    });
    _libraryTaskSubscription = _libraryTaskStates.listen((event) {
      _applyLibraryTaskState(event.state);
    });
    _requestFailureSubscription = _requestFailures.listen(
      _handleRequestFailure,
    );
    _peerMetadataSubscription = _peerMetadataStatuses.listen(
      _applyPeerMetadataStatus,
    );
    _peerMetadataProgressSubscription = _peerMetadataProgresses.listen(
      _applyPeerMetadataProgress,
    );
    _appleMusicSyncProgressSubscription = _appleMusicSyncProgresses.listen(
      _applyAppleMusicSyncProgress,
    );
  }

  /// Keeps how far the sync of an Apple Music library is, while one started
  /// here runs: a signal that comes while none does is of a sync that ended.
  void _applyAppleMusicSyncProgress(AppleMusicSyncProgressUpdated update) {
    // Only while a sync request is in flight: not while a sign-in dialog
    // waits, when a late signal is of the sync that was rejected.
    if (!_appleMusicSyncs.containsKey(update.libraryId)) return;
    if (_appleMusicSyncProgress[update.libraryId] == update.progress) return;
    _appleMusicSyncProgress[update.libraryId] = update.progress;
    notifyListeners();
  }

  void _applyPeerMetadataProgress(PeerMetadataSyncProgressUpdated progress) {
    final applied = progress.applied.toInt();
    final total = progress.total?.toInt();
    final previous = _peerSyncProgresses[progress.libraryId];
    if (previous != null &&
        previous.applied == applied &&
        previous.total == total) {
      return;
    }
    _peerSyncProgresses[progress.libraryId] = PeerSyncProgress(
      applied: applied,
      total: total,
    );
    notifyListeners();
  }

  void _applyPeerMetadataStatus(PeerMetadataSyncStatusUpdated status) {
    final existing = _peerSyncStatuses[status.libraryId];
    final ownerChanged =
        existing != null &&
        existing.ownerFingerprint != status.ownerFingerprint;
    final changed =
        existing == null ||
        existing.retrying != status.retrying ||
        ownerChanged;
    if (existing == null) {
      _peerSyncStatuses[status.libraryId] = _PeerSyncStatus(
        status.ownerFingerprint,
        status.retrying,
      );
    } else {
      existing
        ..retrying = status.retrying
        ..ownerFingerprint = status.ownerFingerprint;
    }
    // A completed pass, or a different owner taking over the library, ends the
    // measured run; its counts must not linger into the next one.
    final progressCleared =
        (!status.retrying || ownerChanged) &&
        _peerSyncProgresses.remove(status.libraryId) != null;
    if (!status.retrying) {
      // A pass that completed for this replica ends a tracked initial sync,
      // as content landing does.
      if (_initialPeerSync?.libraryId == status.libraryId) {
        _completeInitialPeerSync(TaskStatus.finished);
      }
      if (changed || progressCleared) notifyListeners();
      return;
    }
    final initial = _initialPeerSync;
    var initialChanged = false;
    if (initial != null &&
        initial.libraryId == status.libraryId &&
        initial.status == TaskStatus.working &&
        !initial.retrying) {
      initial.retrying = true;
      initialChanged = true;
    }
    if (changed || initialChanged || progressCleared) notifyListeners();
  }

  void _completeInitialPeerSync(TaskStatus status) {
    final initial = _initialPeerSync;
    if (initial == null || initial.status != TaskStatus.working) return;
    initial.status = status;
    final recordId = initial.recordId;
    if (status == TaskStatus.finished) {
      final nestedNavigator = _peerSyncInitializeUsesLibraryNavigator.remove(
        recordId,
      );
      if (nestedNavigator != null) {
        if (_navigate case final navigate?) {
          navigate('/library');
        } else if (nestedNavigator) {
          $replace('/library');
        } else {
          $$replace('/library');
        }
      }
    }
    if (status != TaskStatus.working) _initialPeerSync = null;
    _peerSyncCompleters.remove(recordId)?.complete(status);
    notifyListeners();
  }

  void _handleRequestFailure(RequestFailedResponse response) {
    final id = response.callId?.toInt();
    if (id == null) return;
    final pending = _pendingTaskCalls.remove(id);
    if (pending == null) return;
    final failure = RequestFailure(
      response.request,
      response.kind,
      response.detail,
      response.cause,
      id,
    );
    switch (pending.task) {
      case LibraryTaskKind.scan:
        _updateScanProgress(
          pending.recordId,
          0,
          0,
          ScanTaskPhase.indexFiles,
          TaskStatus.failed,
          _scanTasks[pending.recordId]?.initialize ?? false,
          error: failure.detail,
          failure: failure,
        );
        _completeStatusWaiter(
          _scanCompleters.remove(pending.recordId),
          TaskStatus.failed,
        );
      case LibraryTaskKind.analyze:
        _updateAnalyzeProgress(
          pending.recordId,
          0,
          0,
          TaskStatus.failed,
          _analysisInitializeIntent.remove(pending.recordId) ?? false,
          error: failure.detail,
          failure: failure,
        );
        _completeVoidWaiter(_analyzeCompleters.remove(pending.recordId));
      case LibraryTaskKind.deduplicate:
        _updateDeduplicateProgress(
          pending.recordId,
          0,
          0,
          TaskStatus.failed,
          error: failure.detail,
          failure: failure,
        );
        _completeVoidWaiter(_deduplicateCompleters.remove(pending.recordId));
    }
    if (pending.fromButton) {
      _failureFeedback.add(failure);
    }
  }

  void _forgetTaskCalls(String recordId, LibraryTaskKind task) {
    _pendingTaskCalls.removeWhere(
      (_, pending) => pending.recordId == recordId && pending.task == task,
    );
  }

  void _bumpTaskGeneration(String recordId, LibraryTaskKind task) {
    final key = (recordId, task);
    _taskGenerations[key] = (_taskGenerations[key] ?? 0) + 1;
  }

  /// Records the run that a record's task is currently following.
  void _followRun(String recordId, LibraryTaskKind task, String runId) {
    _taskRunIds[(recordId, task)] = runId;
    _pendingTaskCalls.removeWhere((_, pending) {
      if (!pending.dispatched &&
          pending.recordId == recordId &&
          pending.task == task) {
        pending.cancelled = true;
        return true;
      }
      return false;
    });
  }

  /// Whether a state from [runId] still describes the run the task follows.
  /// A state from an older run can arrive after a newer run has started, and
  /// it must not replace the newer run's progress or settle its waiter.
  bool _isCurrentRun(String recordId, LibraryTaskKind task, String runId) {
    final currentRunId = _taskRunIds[(recordId, task)];
    return currentRunId == null || currentRunId == runId;
  }

  Stream<RequestFailure> get failureFeedback => _failureFeedback.stream;

  void _applyLibraryTaskState(LibraryTaskState state) {
    switch (state) {
      case LibraryTaskStateNotRunning():
        return;
      case LibraryTaskStateScanRunning(
        :final recordId,
        :final runId,
        :final progress,
        :final total,
        :final phase,
      ):
        _followRun(recordId, LibraryTaskKind.scan, runId);
        _updateScanProgress(
          recordId,
          progress,
          total,
          phase,
          TaskStatus.working,
          getScanTaskProgress(recordId)?.initialize ?? false,
        );
      // The cache is not cleared per progress tick; `LibraryTaskStateScanEnded`
      // clears it when the scan finishes, is cancelled, or fails, and
      // `LibraryContentChanged` clears it whenever content actually changes.
      case LibraryTaskStateScanEnded(
        :final recordId,
        :final runId,
        :final progress,
        :final total,
        :final phase,
        :final outcome,
      ):
        if (!_isCurrentRun(recordId, LibraryTaskKind.scan, runId)) return;
        _forgetTaskCalls(recordId, LibraryTaskKind.scan);
        final status = switch (outcome) {
          ScanOutcomeFinished() => TaskStatus.finished,
          ScanOutcomeCancelled() => TaskStatus.cancelled,
          _ => TaskStatus.failed,
        };
        _updateScanProgress(
          recordId,
          progress,
          total,
          phase,
          status,
          getScanTaskProgress(recordId)?.initialize ?? false,
          error: outcome is ScanOutcomeFailed ? 'Scan failed' : null,
          scanFailure: outcome is ScanOutcomeFailed ? outcome.value : null,
        );
        if (status == TaskStatus.finished &&
            getScanTaskProgress(recordId)?.initialize == true) {
          final nestedNavigator = _scanInitializeUsesLibraryNavigator.remove(
            recordId,
          );
          if (nestedNavigator != null) {
            if (_navigate case final navigate?) {
              navigate('/library');
            } else if (nestedNavigator) {
              $replace('/library');
            } else {
              $$replace('/library');
            }
          }
        }
        _scanCompleters.remove(recordId)?.complete(status);
        CollectionCache().clearAll();
      case LibraryTaskStateAnalysisRunning(
        :final recordId,
        :final runId,
        :final progress,
        :final total,
      ):
        _followRun(recordId, LibraryTaskKind.analyze, runId);
        _updateAnalyzeProgress(
          recordId,
          progress,
          total,
          TaskStatus.working,
          getAnalyzeTaskProgress(recordId)?.isInitializeTask ??
              _analysisInitializeIntent[recordId] ??
              false,
        );
      case LibraryTaskStateAnalysisEnded(
        :final recordId,
        :final runId,
        :final progress,
        :final total,
        :final outcome,
      ):
        if (!_isCurrentRun(recordId, LibraryTaskKind.analyze, runId)) return;
        _forgetTaskCalls(recordId, LibraryTaskKind.analyze);
        final status = switch (outcome) {
          AnalysisOutcomeFinished() => TaskStatus.finished,
          AnalysisOutcomeCancelled() => TaskStatus.cancelled,
          _ => TaskStatus.failed,
        };
        final savedInitializeIntent = _analysisInitializeIntent.remove(
          recordId,
        );
        _updateAnalyzeProgress(
          recordId,
          progress,
          total,
          status,
          getAnalyzeTaskProgress(recordId)?.isInitializeTask ??
              savedInitializeIntent ??
              false,
          analysisFailure: outcome is AnalysisOutcomeFailed
              ? outcome.value
              : null,
        );
        _completeVoidWaiter(_analyzeCompleters.remove(recordId));
      case LibraryTaskStateDeduplicationRunning(
        :final recordId,
        :final runId,
        :final progress,
        :final total,
      ):
        _followRun(recordId, LibraryTaskKind.deduplicate, runId);
        _updateDeduplicateProgress(
          recordId,
          progress,
          total,
          TaskStatus.working,
        );
      case LibraryTaskStateDeduplicationEnded(
        :final recordId,
        :final runId,
        :final progress,
        :final total,
        :final outcome,
      ):
        if (!_isCurrentRun(recordId, LibraryTaskKind.deduplicate, runId)) {
          return;
        }
        _forgetTaskCalls(recordId, LibraryTaskKind.deduplicate);
        final status = switch (outcome) {
          DeduplicationOutcomeFinished() => TaskStatus.finished,
          DeduplicationOutcomeCancelled() => TaskStatus.cancelled,
          _ => TaskStatus.failed,
        };
        _updateDeduplicateProgress(
          recordId,
          progress,
          total,
          status,
          deduplicationFailure: outcome is DeduplicationOutcomeFailed
              ? outcome.value
              : null,
        );
        _completeVoidWaiter(_deduplicateCompleters.remove(recordId));
    }
  }

  void _updateScanProgress(
    String recordId,
    int progress,
    int total,
    ScanTaskPhase phase,
    TaskStatus status,
    bool initialize, {
    String? error,
    RequestFailure? failure,
    ScanFailure? scanFailure,
  }) {
    final task = _scanTasks.putIfAbsent(
      recordId,
      () => ScanTaskProgress(
        recordId: recordId,
        progress: progress,
        total: total,
        phase: phase,
        status: status,
        initialize: initialize,
      ),
    );
    task
      ..progress = progress
      ..total = total
      ..phase = phase
      ..status = status
      ..initialize = initialize;
    if (status == TaskStatus.failed) {
      task
        ..error = error
        ..failure = failure
        ..scanFailure = scanFailure;
    } else {
      task
        ..error = null
        ..scanFailure = null
        ..failure = null;
    }
    notifyListeners();
  }

  void _updateAnalyzeProgress(
    String recordId,
    int progress,
    int total,
    TaskStatus status,
    bool initialize, {
    String? error,
    RequestFailure? failure,
    AnalysisFailure? analysisFailure,
  }) {
    final task = _analyzeTasks.putIfAbsent(
      recordId,
      () => AnalyzeTaskProgress(
        recordId: recordId,
        progress: progress,
        total: total,
        status: status,
        isInitializeTask: initialize,
      ),
    );
    task
      ..progress = progress
      ..total = total
      ..status = status
      ..isInitializeTask = initialize;
    if (status == TaskStatus.failed) {
      task
        ..error = error
        ..failure = failure
        ..analysisFailure = analysisFailure;
    } else {
      task
        ..error = null
        ..failure = null
        ..analysisFailure = null;
    }
    notifyListeners();
  }

  void _updateDeduplicateProgress(
    String recordId,
    int progress,
    int total,
    TaskStatus status, {
    String? error,
    RequestFailure? failure,
    DeduplicationFailure? deduplicationFailure,
  }) {
    final task = _deduplicateTasks.putIfAbsent(
      recordId,
      () => DeduplicateTaskProgress(
        recordId: recordId,
        progress: progress,
        total: total,
        status: status,
      ),
    );
    task
      ..progress = progress
      ..total = total
      ..status = status;
    if (status == TaskStatus.failed) {
      task
        ..error = error
        ..failure = failure
        ..deduplicationFailure = deduplicationFailure;
    } else {
      task
        ..error = null
        ..failure = null
        ..deduplicationFailure = null;
    }
    notifyListeners();
  }

  void _completeVoidWaiter(Completer<void>? completer) {
    if (completer != null && !completer.isCompleted) {
      completer.complete();
    }
  }

  void _completeStatusWaiter(
    Completer<TaskStatus>? completer,
    TaskStatus status,
  ) {
    if (completer != null && !completer.isCompleted) {
      completer.complete(status);
    }
  }

  void clearAll(String recordId) {
    _pendingTaskCalls.removeWhere((_, pending) => pending.recordId == recordId);
    for (final task in LibraryTaskKind.values) {
      final key = (recordId, task);
      _taskRunIds[key] = '__cleared_${_nextClearedRunSequence++}';
      _bumpTaskGeneration(recordId, task);
    }
    _completeStatusWaiter(
      _scanCompleters.remove(recordId),
      TaskStatus.cancelled,
    );
    _scanTasks.remove(recordId);
    _scanInitializeUsesLibraryNavigator.remove(recordId);

    _completeVoidWaiter(_analyzeCompleters.remove(recordId));
    _analyzeTasks.remove(recordId);
    _analysisInitializeIntent.remove(recordId);

    _completeVoidWaiter(_deduplicateCompleters.remove(recordId));
    _deduplicateTasks.remove(recordId);

    if (_initialPeerSync?.recordId == recordId) {
      _initialPeerSync!.status = TaskStatus.cancelled;
      _initialPeerSync = null;
      _peerSyncInitializeUsesLibraryNavigator.remove(recordId);
      _completeStatusWaiter(
        _peerSyncCompleters.remove(recordId),
        TaskStatus.cancelled,
      );
    }
    notifyListeners();
  }

  Future<EmptyLibraryCleanupResponse> requestEmptyLibraryCleanup(
    String recordId, {
    EmptyLibraryCleanupProposal? confirmation,
  }) async {
    final signal = await awaitResponse(
      'EmptyLibraryCleanupRequest',
      EmptyLibraryCleanupResponse.rustSignalStream,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) => EmptyLibraryCleanupRequest(
        recordId: recordId,
        confirmation: confirmation,
        callId: callId,
      ).sendSignalToRust(),
    );
    return signal.message;
  }

  Future<void> scanLibrary(
    String recordId, {
    bool isInitializeTask = false,
    bool force = false,
    Uint64? callId,
  }) async {
    if (_scanTasks[recordId]?.status == TaskStatus.working) return;
    _bumpTaskGeneration(recordId, LibraryTaskKind.scan);
    final requestCallId = callId ?? nextCallId();
    _pendingTaskCalls[requestCallId.toInt()] = _PendingLibraryTaskCall(
      recordId: recordId,
      task: LibraryTaskKind.scan,
      fromButton: callId != null,
      dispatched: true,
    );
    if (isInitializeTask) {
      _scanInitializeUsesLibraryNavigator[recordId] = $hasLibraryNavigator;
      if (_navigate case final navigate?) {
        navigate('/scanning');
      } else if ($hasLibraryNavigator) {
        $replace('/scanning');
      } else {
        $$replace('/scanning');
      }
    }
    _scanCompleters.putIfAbsent(recordId, Completer<TaskStatus>.new);
    _updateScanProgress(
      recordId,
      0,
      0,
      ScanTaskPhase.indexFiles,
      TaskStatus.working,
      isInitializeTask,
    );
    final request = ScanAudioLibraryRequest(
      force: force,
      callId: requestCallId,
    );
    if (_sendScanRequest case final send?) {
      send(request);
    } else {
      request.sendSignalToRust();
    }
  }

  double _workloadFactorForPerformanceLevel(String? performanceLevel) {
    return switch (performanceLevel) {
      'balance' => 0.5,
      'battery' => 0.25,
      _ => 0.75,
    };
  }

  Future<double> _readAnalysisWorkloadFactor() async {
    final read = _readSetting ?? $settingsManager.getValue<String>;
    final performanceLevel = await read(kAnalysisPerformanceLevelKey);
    return _workloadFactorForPerformanceLevel(performanceLevel);
  }

  Future<void> analyzeLibrary(
    String recordId, [
    bool initialize = false,
    Uint64? callId,
  ]) async {
    if (_analyzeTasks[recordId]?.status == TaskStatus.working) return;
    _bumpTaskGeneration(recordId, LibraryTaskKind.analyze);
    final requestCallId = callId ?? nextCallId();
    final callKey = requestCallId.toInt();
    final pending = _PendingLibraryTaskCall(
      recordId: recordId,
      task: LibraryTaskKind.analyze,
      fromButton: callId != null,
    );
    _pendingTaskCalls[callKey] = pending;
    _analysisInitializeIntent[recordId] = initialize;
    _analyzeCompleters.putIfAbsent(recordId, Completer<void>.new);
    _updateAnalyzeProgress(recordId, 0, 0, TaskStatus.working, initialize);

    final preAwaitRunId = _taskRunIds[(recordId, LibraryTaskKind.analyze)];
    final double workloadFactor;
    try {
      workloadFactor = await _readAnalysisWorkloadFactor();
    } catch (error) {
      final wasCurrentPending = identical(_pendingTaskCalls[callKey], pending);
      if (wasCurrentPending) {
        _pendingTaskCalls.remove(callKey);
      }
      if (!_disposed &&
          !pending.cancelled &&
          wasCurrentPending &&
          _taskRunIds[(recordId, LibraryTaskKind.analyze)] == preAwaitRunId) {
        _updateAnalyzeProgress(
          recordId,
          0,
          0,
          TaskStatus.failed,
          _analysisInitializeIntent.remove(recordId) ?? false,
          error: error.toString(),
        );
        _completeVoidWaiter(_analyzeCompleters.remove(recordId));
      }
      return;
    }
    if (_disposed ||
        pending.cancelled ||
        !identical(_pendingTaskCalls[callKey], pending) ||
        _taskRunIds[(recordId, LibraryTaskKind.analyze)] != preAwaitRunId ||
        _analyzeTasks[recordId]?.status != TaskStatus.working) {
      if (identical(_pendingTaskCalls[callKey], pending)) {
        _pendingTaskCalls.remove(callKey);
      }
      return;
    }

    pending.dispatched = true;
    final request = AnalyzeAudioLibraryRequest(
      workloadFactor: workloadFactor,
      callId: requestCallId,
    );
    if (_sendAnalyzeRequest case final send?) {
      send(request);
    } else {
      request.sendSignalToRust();
    }
  }

  Future<void> deduplicateLibrary(String recordId, {Uint64? callId}) async {
    if (_deduplicateTasks[recordId]?.status == TaskStatus.working) return;
    _bumpTaskGeneration(recordId, LibraryTaskKind.deduplicate);
    final requestCallId = callId ?? nextCallId();
    final callKey = requestCallId.toInt();
    final pending = _PendingLibraryTaskCall(
      recordId: recordId,
      task: LibraryTaskKind.deduplicate,
      fromButton: callId != null,
    );
    _pendingTaskCalls[callKey] = pending;
    _deduplicateCompleters.putIfAbsent(recordId, Completer<void>.new);
    _updateDeduplicateProgress(recordId, 0, 0, TaskStatus.working);

    final preAwaitRunId = _taskRunIds[(recordId, LibraryTaskKind.deduplicate)];
    final double workloadFactor;
    final String similarityLevel;
    try {
      workloadFactor = await _readAnalysisWorkloadFactor();
      if (_disposed ||
          pending.cancelled ||
          !identical(_pendingTaskCalls[callKey], pending) ||
          _taskRunIds[(recordId, LibraryTaskKind.deduplicate)] !=
              preAwaitRunId ||
          _deduplicateTasks[recordId]?.status != TaskStatus.working) {
        if (identical(_pendingTaskCalls[callKey], pending)) {
          _pendingTaskCalls.remove(callKey);
        }
        return;
      }
      final read = _readSetting ?? $settingsManager.getValue<String>;
      similarityLevel = await read(kDeduplicateThresholdKey) ?? '0.85';
    } catch (error) {
      final wasCurrentPending = identical(_pendingTaskCalls[callKey], pending);
      if (wasCurrentPending) {
        _pendingTaskCalls.remove(callKey);
      }
      if (!_disposed &&
          !pending.cancelled &&
          wasCurrentPending &&
          _taskRunIds[(recordId, LibraryTaskKind.deduplicate)] ==
              preAwaitRunId) {
        _updateDeduplicateProgress(
          recordId,
          0,
          0,
          TaskStatus.failed,
          error: error.toString(),
        );
        _completeVoidWaiter(_deduplicateCompleters.remove(recordId));
      }
      return;
    }
    final similarityThreshold = double.tryParse(similarityLevel) ?? 0.85;
    if (_disposed ||
        pending.cancelled ||
        !identical(_pendingTaskCalls[callKey], pending) ||
        _taskRunIds[(recordId, LibraryTaskKind.deduplicate)] != preAwaitRunId ||
        _deduplicateTasks[recordId]?.status != TaskStatus.working) {
      if (identical(_pendingTaskCalls[callKey], pending)) {
        _pendingTaskCalls.remove(callKey);
      }
      return;
    }

    pending.dispatched = true;
    final request = DeduplicateAudioLibraryRequest(
      similarityThreshold: similarityThreshold,
      workloadFactor: workloadFactor,
      callId: requestCallId,
    );
    if (_sendDeduplicateRequest case final send?) {
      send(request);
    } else {
      request.sendSignalToRust();
    }
  }

  ScanTaskProgress? getScanTaskProgress(String? recordId) {
    return _scanTasks[recordId];
  }

  /// Whether any library scan is running right now, from the last task state
  /// seen (or the scan request itself): true from a scan's start until it
  /// finished, was cancelled, or failed.
  bool get isScanning =>
      _scanTasks.values.any((task) => task.status == TaskStatus.working);

  AnalyzeTaskProgress? getAnalyzeTaskProgress(String recordId) {
    return _analyzeTasks[recordId];
  }

  DeduplicateTaskProgress? getDeduplicateTaskProgress(String recordId) {
    return _deduplicateTasks[recordId];
  }

  Future<TaskStatus> waitForScanToComplete(String recordId) {
    final taskProgress = getScanTaskProgress(recordId);
    if (taskProgress == null || taskProgress.status != TaskStatus.working) {
      return Future.value(taskProgress?.status ?? TaskStatus.finished);
    }

    final existed = _scanCompleters[recordId];
    if (existed != null) return existed.future;

    _scanCompleters[recordId] = Completer<TaskStatus>();
    return _scanCompleters[recordId]!.future;
  }

  Future<void> waitForAnalyzeToComplete(String recordId) {
    final existed = _analyzeCompleters[recordId];
    if (existed != null) return existed.future;

    final taskProgress = getAnalyzeTaskProgress(recordId);
    if (taskProgress != null && taskProgress.status != TaskStatus.working) {
      return Future.value();
    }
    if (taskProgress == null) {
      return Future.value();
    }

    _analyzeCompleters[recordId] = Completer<void>();
    return _analyzeCompleters[recordId]!.future;
  }

  Future<void> waitForDeduplicateToComplete(String recordId) {
    final existed = _deduplicateCompleters[recordId];
    if (existed != null) return existed.future;

    final taskProgress = getDeduplicateTaskProgress(recordId);
    if (taskProgress != null && taskProgress.status != TaskStatus.working) {
      return Future.value();
    }
    if (taskProgress == null) {
      return Future.value();
    }

    _deduplicateCompleters[recordId] = Completer<void>();
    return _deduplicateCompleters[recordId]!.future;
  }

  /// Whether a sync of [libraryId] with its shared folder, started here, has
  /// not ended yet.
  bool isShareSyncing(String libraryId) => _shareSyncs.containsKey(libraryId);

  /// Whether a sync of the Apple Music library of the record [libraryId] with
  /// the user's Apple Music account, started here, has not ended yet: the
  /// whole of it, from the sign-in it may need to what it tells at its end
  /// (see [runAppleMusicSync]).
  bool isAppleMusicSyncing(String libraryId) =>
      _appleMusicSyncs.containsKey(libraryId) ||
      _appleMusicSyncFlows.containsKey(libraryId);

  /// How far the running sync of the Apple Music library of the record
  /// [libraryId] is, from 0 to 1, or null while none runs or it has not said.
  double? appleMusicSyncProgress(String libraryId) =>
      isAppleMusicSyncing(libraryId)
      ? _appleMusicSyncProgress[libraryId]
      : null;

  /// Whether the choice of whether the Apple Music library of the record
  /// [libraryId] syncs Rune's mixes is being saved.
  bool isSavingAppleMusicSyncMixes(String libraryId) =>
      _appleMusicSyncMixesSaving.containsKey(libraryId);

  /// Whether the Apple Music library of the record [libraryId] syncs Rune's
  /// mixes: as being saved, or as saved here last until its record, which says
  /// [recorded], changes, as it does once the hub tells the saved choice or
  /// records taken over with their own; else as its record tells; off when
  /// nothing tells.
  bool appleMusicSyncMixes(String libraryId, bool? recorded) {
    final saving = _appleMusicSyncMixesSaving[libraryId];
    if (saving != null) return saving;
    final saved = _appleMusicSyncMixesChosen[libraryId];
    if (saved != null) {
      if (saved.recorded == recorded) return saved.chosen;
      // The record changed since: it tells from now on.
      _appleMusicSyncMixesChosen.remove(libraryId);
    }
    return recorded ?? false;
  }

  /// Saves whether the Apple Music library of the record [libraryId], whose
  /// record says [recorded], syncs Rune's mixes. A save that fails throws, and
  /// what is shown goes back to what it was. One while another is saved is not
  /// made.
  Future<void> setAppleMusicSyncMixes(
    String libraryId,
    bool enabled, {
    bool? recorded,
  }) async {
    if (_appleMusicSyncMixesSaving.containsKey(libraryId)) return;
    _appleMusicSyncMixesSaving[libraryId] = enabled;
    notifyListeners();
    try {
      await _setAppleMusicSyncMixes(libraryId, enabled);
      _appleMusicSyncMixesChosen[libraryId] = (
        chosen: enabled,
        recorded: recorded,
      );
    } finally {
      _appleMusicSyncMixesSaving.remove(libraryId);
      if (!_disposed) notifyListeners();
    }
  }

  /// Runs [flow], a sync of the Apple Music library of the record [libraryId]
  /// with all it takes, as a page runs it from a click: the library counts as
  /// syncing from its start to its end, and a call while one runs joins it.
  Future<void> runAppleMusicSync(
    String libraryId,
    Future<void> Function() flow,
  ) {
    final running = _appleMusicSyncFlows[libraryId];
    if (running != null) return running;
    final run = Future<void>.sync(flow).whenComplete(() {
      _appleMusicSyncFlows.remove(libraryId);
      _appleMusicSyncProgress.remove(libraryId);
      if (!_disposed) notifyListeners();
    });
    _appleMusicSyncFlows[libraryId] = run;
    notifyListeners();
    return run;
  }

  /// Whether the replica library [libraryId] is having a metadata sync pass
  /// fail and retried right now.
  bool isPeerRetrying(String libraryId) =>
      _peerSyncStatuses[libraryId]?.retrying ?? false;

  /// Whether the replica library [libraryId] is syncing metadata with its
  /// peer right now: a pass is being retried, its initial sync is still being
  /// tracked, or the hub is reporting measured work of a running pass.
  bool isPeerSyncing(String libraryId) {
    if (isPeerRetrying(libraryId)) return true;
    if (_peerSyncProgresses.containsKey(libraryId)) return true;
    final initial = _initialPeerSync;
    return initial != null &&
        initial.libraryId == libraryId &&
        initial.status == TaskStatus.working;
  }

  /// The measured work of the running metadata sync of [libraryId], or null
  /// when the hub has reported none (an idle peer, or a pass with nothing
  /// measured yet).
  PeerSyncProgress? getPeerSyncProgress(String libraryId) =>
      _peerSyncProgresses[libraryId];

  /// The initial metadata sync tracked for the record [recordId], if any.
  PeerInitialSyncProgress? getPeerInitialSync(String? recordId) {
    final initial = _initialPeerSync;
    return initial != null && initial.recordId == recordId ? initial : null;
  }

  /// Whether a local library scan, analysis, deduplication, or peer metadata
  /// sync is currently running: the long-running wait window for background
  /// shader warmup, and what keeps the Android sync foreground service up.
  bool get hasActiveInitializationWork {
    if (_scanTasks.values.any((task) => task.status == TaskStatus.working)) {
      return true;
    }
    if (_analyzeTasks.values.any((task) => task.status == TaskStatus.working)) {
      return true;
    }
    if (_deduplicateTasks.values.any(
      (task) => task.status == TaskStatus.working,
    )) {
      return true;
    }
    final initial = _initialPeerSync;
    if (initial != null && initial.status == TaskStatus.working) {
      return true;
    }
    if (_peerSyncProgresses.isNotEmpty) return true;
    return _peerSyncStatuses.values.any((status) => status.retrying);
  }

  /// Tracks the initial metadata sync of the freshly added replica opened as
  /// [recordId]: the '/scanning' page is shown until the peer's first pass
  /// has landed, and '/library' is shown then. The returned future completes
  /// with the sync's outcome; [cancelPeerInitialSync] settles it as cancelled.
  Future<TaskStatus> trackPeerInitialSync(
    String recordId, {
    required String libraryId,
    required String ownerFingerprint,
  }) {
    _initialPeerSync = PeerInitialSyncProgress(
      recordId: recordId,
      libraryId: libraryId,
      ownerFingerprint: ownerFingerprint,
    );
    _peerSyncInitializeUsesLibraryNavigator[recordId] = $hasLibraryNavigator;
    if (_navigate case final navigate?) {
      navigate('/scanning');
    } else if ($hasLibraryNavigator) {
      $replace('/scanning');
    } else {
      $$replace('/scanning');
    }
    final completer = _peerSyncCompleters.putIfAbsent(
      recordId,
      Completer<TaskStatus>.new,
    );
    notifyListeners();
    return completer.future;
  }

  /// Stops tracking the initial sync of [recordId], as its scanning page's
  /// skip leaves it. The replica keeps syncing in the background.
  void cancelPeerInitialSync(String recordId) {
    final initial = getPeerInitialSync(recordId);
    if (initial == null) return;
    initial.status = TaskStatus.cancelled;
    _peerSyncInitializeUsesLibraryNavigator.remove(recordId);
    _initialPeerSync = null;
    _peerSyncCompleters.remove(recordId)?.complete(TaskStatus.cancelled);
    notifyListeners();
  }

  /// Syncs a library stored in a shared folder with that folder now, and
  /// returns why the pass failed, or null when it succeeded. The sync is
  /// tracked here and not by the page that started it, so the page still shows
  /// it as running after being left and opened again. A call for a library
  /// whose sync has not ended joins that sync.
  Future<ShareSyncFailure?> syncShareLibrary(String libraryId) {
    final running = _shareSyncs[libraryId];
    if (running != null) return running;
    final sync = _syncShareLibrary(libraryId).whenComplete(() {
      _shareSyncs.remove(libraryId);
      if (!_disposed) notifyListeners();
    });
    _shareSyncs[libraryId] = sync;
    notifyListeners();
    return sync;
  }

  /// Syncs the Apple Music library of the record [libraryId] with the user's
  /// Apple Music account now, and returns why the sync failed, if it did, and
  /// what it changed. It is tracked here as [syncShareLibrary] tracks its
  /// syncs, and a call for a library whose sync has not ended joins that sync.
  Future<SyncAppleMusicLibraryResponse> syncAppleMusicLibrary(
    String libraryId,
  ) {
    final running = _appleMusicSyncs[libraryId];
    if (running != null) return running;
    // A sync begun again, as after a sign-in, starts from nothing.
    _appleMusicSyncProgress.remove(libraryId);
    final sync = _syncAppleMusicLibrary(libraryId).whenComplete(() {
      _appleMusicSyncs.remove(libraryId);
      _appleMusicSyncProgress.remove(libraryId);
      if (!_disposed) notifyListeners();
    });
    _appleMusicSyncs[libraryId] = sync;
    notifyListeners();
    return sync;
  }

  Future<void> cancelTask(
    String recordId,
    CancelTaskType type, {
    Uint64? callId,
  }) async {
    final taskKind = switch (type) {
      CancelTaskType.scanAudioLibrary => LibraryTaskKind.scan,
      CancelTaskType.analyzeAudioLibrary => LibraryTaskKind.analyze,
      CancelTaskType.deduplicateAudioLibrary => LibraryTaskKind.deduplicate,
    };

    final pendingStartEntries = _pendingTaskCalls.entries
        .where(
          (entry) =>
              !entry.value.dispatched &&
              !entry.value.cancelled &&
              entry.value.recordId == recordId &&
              entry.value.task == taskKind,
        )
        .toList();
    if (pendingStartEntries.isNotEmpty) {
      for (final entry in pendingStartEntries) {
        entry.value.cancelled = true;
        _pendingTaskCalls.remove(entry.key);
      }
      switch (taskKind) {
        case LibraryTaskKind.scan:
          _updateScanProgress(
            recordId,
            0,
            0,
            ScanTaskPhase.indexFiles,
            TaskStatus.cancelled,
            _scanTasks[recordId]?.initialize ?? false,
          );
          _completeStatusWaiter(
            _scanCompleters.remove(recordId),
            TaskStatus.cancelled,
          );
        case LibraryTaskKind.analyze:
          _updateAnalyzeProgress(
            recordId,
            0,
            0,
            TaskStatus.cancelled,
            _analysisInitializeIntent.remove(recordId) ?? false,
          );
          _completeVoidWaiter(_analyzeCompleters.remove(recordId));
        case LibraryTaskKind.deduplicate:
          _updateDeduplicateProgress(recordId, 0, 0, TaskStatus.cancelled);
          _completeVoidWaiter(_deduplicateCompleters.remove(recordId));
      }
      return;
    }

    final generation = _taskGenerations[(recordId, taskKind)] ?? 0;
    try {
      final response = await awaitResponse(
        'CancelTaskRequest',
        _cancelTaskResponses,
        failures: _requestFailures,
        responseCallId: (response) => response.callId?.toInt(),
        send: (id) {
          final request = CancelTaskRequest(
            recordId: recordId,
            rType: type,
            callId: id,
          );
          if (_dispatchCancelRequest case final dispatch?) {
            dispatch(request);
          } else {
            request.sendSignalToRust();
          }
        },
      );
      if (!_disposed &&
          (_taskGenerations[(recordId, taskKind)] ?? 0) == generation) {
        _applyLibraryTaskState(response.state);
      }
    } on RequestFailure catch (failure) {
      if (!_disposed &&
          (_taskGenerations[(recordId, taskKind)] ?? 0) == generation) {
        _failureFeedback.add(
          callId == null
              ? failure
              : RequestFailure(
                  failure.request,
                  failure.kind,
                  failure.detail,
                  failure.cause,
                  callId.toInt(),
                ),
        );
      }
    } on TimeoutException {
      // The hub may still process cancellation after the client deadline.
    }
  }

  void _settleAllWaiters() {
    for (final completer in _scanCompleters.values) {
      _completeStatusWaiter(completer, TaskStatus.cancelled);
    }
    _scanCompleters.clear();
    for (final completer in _analyzeCompleters.values) {
      _completeVoidWaiter(completer);
    }
    _analyzeCompleters.clear();
    for (final completer in _deduplicateCompleters.values) {
      _completeVoidWaiter(completer);
    }
    _deduplicateCompleters.clear();
    for (final completer in _peerSyncCompleters.values) {
      _completeStatusWaiter(completer, TaskStatus.cancelled);
    }
    _peerSyncCompleters.clear();
  }

  @override
  void dispose() {
    _disposed = true;
    _settleAllWaiters();
    _pendingTaskCalls.clear();
    _taskRunIds.clear();
    _taskGenerations.clear();
    _analysisInitializeIntent.clear();
    _libraryContentSubscription?.cancel();
    _libraryTaskSubscription?.cancel();
    _requestFailureSubscription?.cancel();
    _peerMetadataSubscription?.cancel();
    _peerMetadataProgressSubscription?.cancel();
    _appleMusicSyncProgressSubscription?.cancel();
    _failureFeedback.close();
    super.dispose();
  }
}
