import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/providers/library_manager.dart';
import 'package:rune/utils/api/request_failure.dart';

void main() {
  test(
    'library task progress reflects the full state reported by the node',
    () async {
      final states = StreamController<LibraryTaskStateChanged>();
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'library',
            runId: 'run-1',
            progress: 2,
            total: 5,
          ),
        ),
      );
      await pumpEventQueue();
      expect(manager.getAnalyzeTaskProgress('library')?.progress, 2);
      expect(manager.getAnalyzeTaskProgress('library')?.total, 5);
      expect(
        manager.getAnalyzeTaskProgress('library')?.status,
        TaskStatus.working,
      );

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'library',
            runId: 'run-1',
            progress: 2,
            total: 5,
            outcome: AnalysisOutcomeCancelled(),
          ),
        ),
      );
      await pumpEventQueue();
      expect(
        manager.getAnalyzeTaskProgress('library')?.status,
        TaskStatus.cancelled,
      );

      manager.dispose();
      await states.close();
    },
  );

  test(
    'a late cancellation of an old run leaves the restarted run working',
    () async {
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);
      addTearDown(states.close);
      addTearDown(manager.dispose);
      const recordId = 'library';

      const oldRunning = LibraryTaskStateChanged(
        state: LibraryTaskStateScanRunning(
          recordId: recordId,
          runId: 'old-run',
          progress: 1,
          total: 10,
          phase: ScanTaskPhase.indexFiles,
        ),
      );
      const oldCancelled = LibraryTaskStateChanged(
        state: LibraryTaskStateScanEnded(
          recordId: recordId,
          runId: 'old-run',
          progress: 1,
          total: 10,
          phase: ScanTaskPhase.indexFiles,
          outcome: ScanOutcomeCancelled(),
        ),
      );

      states.add(oldRunning);
      expect(manager.getScanTaskProgress(recordId)?.status, TaskStatus.working);
      states.add(oldCancelled);
      expect(
        manager.getScanTaskProgress(recordId)?.status,
        TaskStatus.cancelled,
      );

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateScanRunning(
            recordId: recordId,
            runId: 'new-run',
            progress: 0,
            total: 0,
            phase: ScanTaskPhase.indexFiles,
          ),
        ),
      );
      expect(manager.getScanTaskProgress(recordId)?.status, TaskStatus.working);

      var waiterCompleted = false;
      final waiter = manager.waitForScanToComplete(recordId);
      unawaited(waiter.then((_) => waiterCompleted = true));
      await pumpEventQueue();
      expect(waiterCompleted, isFalse);

      // The old run's cancellation is delivered after the restart.
      states.add(oldCancelled);
      await pumpEventQueue();
      expect(manager.getScanTaskProgress(recordId)?.status, TaskStatus.working);
      expect(waiterCompleted, isFalse);

      // The restarted run's own end still updates the display and waiter.
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateScanEnded(
            recordId: recordId,
            runId: 'new-run',
            progress: 10,
            total: 10,
            phase: ScanTaskPhase.indexFiles,
            outcome: ScanOutcomeFinished(),
          ),
        ),
      );
      await pumpEventQueue();
      expect(
        manager.getScanTaskProgress(recordId)?.status,
        TaskStatus.finished,
      );
      expect(await waiter, TaskStatus.finished);
      expect(waiterCompleted, isTrue);
    },
  );

  test(
    'every task kind maps its own variants to the shared task status',
    () async {
      final states = StreamController<LibraryTaskStateChanged>();
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'library',
            runId: 'run-1',
            progress: 0,
            total: 0,
            outcome: AnalysisOutcomeFailed(
              value: AnalysisFailure.recommendationSyncFailed,
            ),
          ),
        ),
      );
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationRunning(
            recordId: 'library',
            runId: 'run-2',
            progress: 40,
            total: 100,
          ),
        ),
      );
      await pumpEventQueue();
      expect(
        manager.getAnalyzeTaskProgress('library')?.status,
        TaskStatus.failed,
      );
      expect(manager.getDeduplicateTaskProgress('library')?.progress, 40);
      expect(
        manager.getDeduplicateTaskProgress('library')?.status,
        TaskStatus.working,
      );

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationEnded(
            recordId: 'library',
            runId: 'run-2',
            progress: 0,
            total: 100,
            outcome: DeduplicationOutcomeFailed(
              value: DeduplicationFailure.comparisonFailed,
            ),
          ),
        ),
      );
      await pumpEventQueue();
      expect(
        manager.getDeduplicateTaskProgress('library')?.status,
        TaskStatus.failed,
      );

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateScanEnded(
            recordId: 'library',
            runId: 'run-3',
            progress: 2,
            total: 9,
            phase: ScanTaskPhase.scanCoverArts,
            outcome: ScanOutcomeFailed(value: ScanFailure.workerFailed),
          ),
        ),
      );
      await pumpEventQueue();
      final scan = manager.getScanTaskProgress('library');
      expect(scan?.status, TaskStatus.failed);
      expect(scan?.phase, ScanTaskPhase.scanCoverArts);
      expect(scan?.error, 'Scan failed');

      manager.dispose();
      await states.close();
    },
  );

  test(
    'library start failures are exposed with their typed running task',
    () async {
      final states = StreamController<LibraryTaskStateChanged>();
      final failures = StreamController<RequestFailedResponse>();
      final requests = <ScanAudioLibraryRequest>[];
      final manager = LibraryManagerProvider(
        sendScanRequest: requests.add,
        libraryTaskStates: states.stream,
        requestFailures: failures.stream,
      );
      final callId = Uint64.fromBigInt(BigInt.from(17));
      await manager.scanLibrary('library', callId: callId);
      final feedback = manager.failureFeedback.first;
      failures.add(
        RequestFailedResponse(
          request: 'diagnostic only',
          callId: requests.single.callId,
          kind: RequestErrorKind.conflict,
          detail: 'Cannot start a library task while scan is running',
          cause: RequestFailureCauseLibraryTaskAlreadyRunning(
            task: LibraryTaskKind.scan,
          ),
        ),
      );
      final failure = await feedback;
      expect(failure.callId, callId.toInt());
      expect(failure.kind, RequestErrorKind.conflict);
      expect(
        failure.cause,
        const RequestFailureCauseLibraryTaskAlreadyRunning(
          task: LibraryTaskKind.scan,
        ),
      );

      manager.dispose();
      await states.close();
      await failures.close();
    },
  );

  test(
    'waitForAnalyzeToComplete waits for a newly started run after a prior run finished',
    () async {
      TestWidgetsFlutterBinding.ensureInitialized();
      final states = StreamController<LibraryTaskStateChanged>.broadcast();
      final manager = LibraryManagerProvider(
        readSetting: (_) async => 'balance',
        sendAnalyzeRequest: (_) {},
        libraryTaskStates: states.stream,
      );

      // Finish an earlier analysis run so the cached status is finished.
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 5,
            total: 5,
            outcome: AnalysisOutcomeFinished(),
          ),
        ),
      );
      await Future<void>.delayed(Duration.zero);
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.finished,
      );

      // Starting a second run must not let waitForAnalyzeToComplete resolve
      // prematurely on the previous run's finished state.
      var completed = false;
      unawaited(manager.analyzeLibrary('lib-1').catchError((_) {}));
      final waiter = manager.waitForAnalyzeToComplete('lib-1').then((_) {
        completed = true;
      });
      await Future<void>.delayed(const Duration(milliseconds: 20));
      expect(completed, isFalse);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-2',
            progress: 5,
            total: 5,
            outcome: AnalysisOutcomeFinished(),
          ),
        ),
      );
      await waiter;
      expect(completed, isTrue);

      manager.dispose();
      await states.close();
    },
  );

  test(
    'clearAll scopes state cleanup to one record and settles its waiters',
    () async {
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);
      addTearDown(states.close);
      addTearDown(manager.dispose);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateScanRunning(
            recordId: 'lib-a',
            runId: 'scan-a',
            progress: 1,
            total: 10,
            phase: ScanTaskPhase.indexFiles,
          ),
        ),
      );
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-a',
            runId: 'analyze-a',
            progress: 2,
            total: 10,
          ),
        ),
      );
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationRunning(
            recordId: 'lib-a',
            runId: 'dedup-a',
            progress: 3,
            total: 10,
          ),
        ),
      );
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-b',
            runId: 'analyze-b',
            progress: 4,
            total: 20,
          ),
        ),
      );

      final scanWaiter = manager.waitForScanToComplete('lib-a');
      final analyzeWaiter = manager.waitForAnalyzeToComplete('lib-a');
      final dedupWaiter = manager.waitForDeduplicateToComplete('lib-a');

      manager.clearAll('lib-a');

      expect(await scanWaiter, TaskStatus.cancelled);
      await analyzeWaiter;
      await dedupWaiter;

      expect(manager.getScanTaskProgress('lib-a'), isNull);
      expect(manager.getAnalyzeTaskProgress('lib-a'), isNull);
      expect(manager.getDeduplicateTaskProgress('lib-a'), isNull);

      final other = manager.getAnalyzeTaskProgress('lib-b');
      expect(other, isNotNull);
      expect(other?.status, TaskStatus.working);
      expect(other?.progress, 4);
      expect(manager.hasActiveInitializationWork, isTrue);
    },
  );

  test(
    'dispose settles pending analyze and deduplicate waiters safely',
    () async {
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);
      addTearDown(states.close);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'a-1',
            progress: 1,
            total: 5,
          ),
        ),
      );
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationRunning(
            recordId: 'lib-1',
            runId: 'd-1',
            progress: 1,
            total: 5,
          ),
        ),
      );

      final analyzeWaiter = manager.waitForAnalyzeToComplete('lib-1');
      final dedupWaiter = manager.waitForDeduplicateToComplete('lib-1');

      manager.dispose();

      await analyzeWaiter;
      await dedupWaiter;
    },
  );

  test(
    'analyzeLibrary marks working synchronously to prevent double-tap reentrancy',
    () async {
      final settingCompleter = Completer<String?>();
      final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
      final manager = LibraryManagerProvider(
        readSetting: (_) => settingCompleter.future,
        sendAnalyzeRequest: analyzeRequests.add,
      );
      addTearDown(manager.dispose);

      final first = manager.analyzeLibrary('lib-1', true);
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.working,
      );
      expect(manager.getAnalyzeTaskProgress('lib-1')?.isInitializeTask, isTrue);
      expect(manager.hasActiveInitializationWork, isTrue);

      final second = manager.analyzeLibrary('lib-1', false);
      settingCompleter.complete('battery');
      await Future.wait([first, second]);

      expect(analyzeRequests, hasLength(1));
      expect(analyzeRequests.single.workloadFactor, closeTo(0.25, 1e-6));
    },
  );

  test(
    'deduplicateLibrary respects the configured analysis performance level',
    () async {
      final dedupRequests = <DeduplicateAudioLibraryRequest>[];
      final manager = LibraryManagerProvider(
        readSetting: (key) async => switch (key) {
          kAnalysisPerformanceLevelKey => 'balance',
          kDeduplicateThresholdKey => '0.91',
          _ => null,
        },
        sendDeduplicateRequest: dedupRequests.add,
      );
      addTearDown(manager.dispose);

      await manager.deduplicateLibrary('lib-1');

      expect(dedupRequests, hasLength(1));
      expect(dedupRequests.single.workloadFactor, closeTo(0.5, 1e-6));
      expect(dedupRequests.single.similarityThreshold, closeTo(0.91, 1e-6));
    },
  );

  test(
    'failed analysis and deduplication preserve backend failure enums',
    () async {
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);
      addTearDown(states.close);
      addTearDown(manager.dispose);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'a-1',
            progress: 1,
            total: 5,
            outcome: AnalysisOutcomeFailed(
              value: AnalysisFailure.recommendationSyncFailed,
            ),
          ),
        ),
      );
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationEnded(
            recordId: 'lib-1',
            runId: 'd-1',
            progress: 2,
            total: 5,
            outcome: DeduplicationOutcomeFailed(
              value: DeduplicationFailure.markingDuplicatesFailed,
            ),
          ),
        ),
      );

      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.analysisFailure,
        AnalysisFailure.recommendationSyncFailed,
      );
      expect(
        manager.getDeduplicateTaskProgress('lib-1')?.deduplicationFailure,
        DeduplicationFailure.markingDuplicatesFailed,
      );
    },
  );

  test(
    'hasActiveInitializationWork reflects active analyze and deduplicate tasks',
    () {
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);
      addTearDown(states.close);
      addTearDown(manager.dispose);

      expect(manager.hasActiveInitializationWork, isFalse);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'a-1',
            progress: 0,
            total: 10,
          ),
        ),
      );
      expect(manager.hasActiveInitializationWork, isTrue);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'a-1',
            progress: 10,
            total: 10,
            outcome: AnalysisOutcomeFinished(),
          ),
        ),
      );
      expect(manager.hasActiveInitializationWork, isFalse);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationRunning(
            recordId: 'lib-1',
            runId: 'd-1',
            progress: 0,
            total: 10,
          ),
        ),
      );
      expect(manager.hasActiveInitializationWork, isTrue);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationEnded(
            recordId: 'lib-1',
            runId: 'd-1',
            progress: 10,
            total: 10,
            outcome: DeduplicationOutcomeFinished(),
          ),
        ),
      );
      expect(manager.hasActiveInitializationWork, isFalse);
    },
  );

  for (final isAnalyze in [true, false]) {
    final name = isAnalyze ? 'analyzeLibrary' : 'deduplicateLibrary';
    test(
      'fromButton RequestFailedResponse exits working and settles waiter for $name',
      () async {
        final failures = StreamController<RequestFailedResponse>.broadcast(
          sync: true,
        );
        final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
        final dedupRequests = <DeduplicateAudioLibraryRequest>[];
        final manager = LibraryManagerProvider(
          readSetting: (_) async => null,
          sendAnalyzeRequest: analyzeRequests.add,
          sendDeduplicateRequest: dedupRequests.add,
          requestFailures: failures.stream,
        );
        addTearDown(failures.close);
        addTearDown(manager.dispose);

        final callId = Uint64.fromBigInt(BigInt.from(isAnalyze ? 101 : 102));
        final feedback = manager.failureFeedback.first;
        TaskStatus? observedStatus;
        String? observedError;
        RequestFailure? observedFailure;
        manager.addListener(() {
          if (isAnalyze) {
            final p = manager.getAnalyzeTaskProgress('lib-1');
            if (p?.status == TaskStatus.failed) {
              observedStatus = p?.status;
              observedError = p?.error;
              observedFailure = p?.failure;
            }
          } else {
            final p = manager.getDeduplicateTaskProgress('lib-1');
            if (p?.status == TaskStatus.failed) {
              observedStatus = p?.status;
              observedError = p?.error;
              observedFailure = p?.failure;
            }
          }
        });

        if (isAnalyze) {
          await manager.analyzeLibrary('lib-1', true, callId);
        } else {
          await manager.deduplicateLibrary('lib-1', callId: callId);
        }
        expect(manager.hasActiveInitializationWork, isTrue);

        var waiterCompleted = false;
        final waiter = (isAnalyze
                ? manager.waitForAnalyzeToComplete('lib-1')
                : manager.waitForDeduplicateToComplete('lib-1'))
            .then((_) => waiterCompleted = true);

        failures.add(
          RequestFailedResponse(
            request: name,
            callId: callId,
            kind: RequestErrorKind.conflict,
            detail: 'Task rejected',
            cause: const RequestFailureCauseLibraryTaskAlreadyRunning(
              task: LibraryTaskKind.scan,
            ),
          ),
        );

        await waiter;
        final emitted = await feedback;
        expect(waiterCompleted, isTrue);
        expect(manager.hasActiveInitializationWork, isFalse);
        expect(observedStatus, TaskStatus.failed);
        expect(observedError, 'Task rejected');
        expect(observedFailure?.callId, callId.toInt());
        expect(emitted.callId, callId.toInt());
      },
    );

    test(
      '$name cleans up working state and settles waiter when reading settings throws',
      () async {
        final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
        final dedupRequests = <DeduplicateAudioLibraryRequest>[];
        final manager = LibraryManagerProvider(
          readSetting: (_) async => throw StateError('settings unavailable'),
          sendAnalyzeRequest: analyzeRequests.add,
          sendDeduplicateRequest: dedupRequests.add,
        );
        addTearDown(manager.dispose);

        final waiter = isAnalyze
            ? manager.waitForAnalyzeToComplete('lib-1')
            : manager.waitForDeduplicateToComplete('lib-1');
        if (isAnalyze) {
          await manager.analyzeLibrary('lib-1', true);
        } else {
          await manager.deduplicateLibrary('lib-1');
        }
        await waiter;

        expect(manager.hasActiveInitializationWork, isFalse);
        expect(analyzeRequests, isEmpty);
        expect(dedupRequests, isEmpty);
        if (isAnalyze) {
          final p = manager.getAnalyzeTaskProgress('lib-1');
          expect(p?.status, TaskStatus.failed);
          expect(p?.error, contains('settings unavailable'));
        } else {
          final p = manager.getDeduplicateTaskProgress('lib-1');
          expect(p?.status, TaskStatus.failed);
          expect(p?.error, contains('settings unavailable'));
        }
      },
    );

    test(
      'cancelTask during settings await aborts $name before dispatch',
      () async {
        final settingCompleter = Completer<String?>();
        final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
        final dedupRequests = <DeduplicateAudioLibraryRequest>[];
        final cancelResponses = StreamController<CancelTaskResponse>.broadcast(
          sync: true,
        );
        final cancelRequests = <CancelTaskRequest>[];
        final manager = LibraryManagerProvider(
          readSetting: (_) => settingCompleter.future,
          sendAnalyzeRequest: analyzeRequests.add,
          sendDeduplicateRequest: dedupRequests.add,
          cancelTaskResponses: cancelResponses.stream,
          dispatchCancelRequest: cancelRequests.add,
        );
        addTearDown(cancelResponses.close);
        addTearDown(manager.dispose);

        final startFuture = isAnalyze
            ? manager.analyzeLibrary('lib-1', false)
            : manager.deduplicateLibrary('lib-1');
        final waiter = isAnalyze
            ? manager.waitForAnalyzeToComplete('lib-1')
            : manager.waitForDeduplicateToComplete('lib-1');

        await manager.cancelTask(
          'lib-1',
          isAnalyze
              ? CancelTaskType.analyzeAudioLibrary
              : CancelTaskType.deduplicateAudioLibrary,
        );
        await waiter;
        expect(manager.hasActiveInitializationWork, isFalse);
        expect(cancelRequests, isEmpty);

        settingCompleter.complete('balance');
        await startFuture;

        expect(analyzeRequests, isEmpty);
        expect(dedupRequests, isEmpty);
        final status = isAnalyze
            ? manager.getAnalyzeTaskProgress('lib-1')?.status
            : manager.getDeduplicateTaskProgress('lib-1')?.status;
        expect(status, TaskStatus.cancelled);
      },
    );

    test(
      'clearAll and restart during settings await invalidates old $name call',
      () async {
        final firstSetting = Completer<String?>();
        final secondSetting = Completer<String?>();
        var reads = 0;
        final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
        final dedupRequests = <DeduplicateAudioLibraryRequest>[];
        final manager = LibraryManagerProvider(
          readSetting: (key) {
            if (key == kDeduplicateThresholdKey) {
              return Future.value('0.85');
            }
            reads++;
            return reads == 1 ? firstSetting.future : secondSetting.future;
          },
          sendAnalyzeRequest: analyzeRequests.add,
          sendDeduplicateRequest: dedupRequests.add,
        );
        addTearDown(manager.dispose);

        final first = isAnalyze
            ? manager.analyzeLibrary('lib-1', false)
            : manager.deduplicateLibrary('lib-1');
        manager.clearAll('lib-1');
        final second = isAnalyze
            ? manager.analyzeLibrary('lib-1', false)
            : manager.deduplicateLibrary('lib-1');

        firstSetting.complete('battery');
        await first;
        expect(analyzeRequests, isEmpty);
        expect(dedupRequests, isEmpty);

        secondSetting.complete('balance');
        await second;
        if (isAnalyze) {
          expect(analyzeRequests, hasLength(1));
          expect(analyzeRequests.single.workloadFactor, closeTo(0.5, 1e-6));
        } else {
          expect(dedupRequests, hasLength(1));
          expect(dedupRequests.single.workloadFactor, closeTo(0.5, 1e-6));
        }
      },
    );
  }

  test(
    'cancelTask failure forwards feedback without overwriting running task state',
    () async {
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final cancelResponses = StreamController<CancelTaskResponse>.broadcast(
        sync: true,
      );
      final failures = StreamController<RequestFailedResponse>.broadcast(
        sync: true,
      );
      final cancelRequests = <CancelTaskRequest>[];
      final manager = LibraryManagerProvider(
        libraryTaskStates: states.stream,
        cancelTaskResponses: cancelResponses.stream,
        requestFailures: failures.stream,
        dispatchCancelRequest: cancelRequests.add,
      );
      addTearDown(states.close);
      addTearDown(cancelResponses.close);
      addTearDown(failures.close);
      addTearDown(manager.dispose);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 7,
            total: 20,
          ),
        ),
      );

      final cancelCallId = Uint64.fromBigInt(BigInt.from(303));
      final feedback = manager.failureFeedback.first;
      final cancelFuture = manager.cancelTask(
        'lib-1',
        CancelTaskType.analyzeAudioLibrary,
        callId: cancelCallId,
      );
      expect(cancelRequests, hasLength(1));
      expect(cancelRequests.single.callId, isNot(cancelCallId));

      failures.add(
        RequestFailedResponse(
          request: 'cancel',
          callId: cancelRequests.single.callId,
          kind: RequestErrorKind.internal,
          detail: 'Cancel rejected',
        ),
      );

      await cancelFuture;
      final failure = await feedback;
      expect(failure.callId, cancelCallId.toInt());
      expect(failure.detail, 'Cancel rejected');

      final running = manager.getAnalyzeTaskProgress('lib-1');
      expect(running?.status, TaskStatus.working);
      expect(running?.progress, 7);
      expect(running?.total, 20);
      expect(running?.error, isNull);
    },
  );

  test(
    'ended failure enums are visible synchronously inside notifyListeners',
    () {
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);
      addTearDown(states.close);
      addTearDown(manager.dispose);

      AnalysisFailure? seenAnalysisFailure;
      DeduplicationFailure? seenDedupFailure;
      manager.addListener(() {
        final a = manager.getAnalyzeTaskProgress('lib-1');
        if (a?.status == TaskStatus.failed) {
          seenAnalysisFailure = a?.analysisFailure;
        }
        final d = manager.getDeduplicateTaskProgress('lib-1');
        if (d?.status == TaskStatus.failed) {
          seenDedupFailure = d?.deduplicationFailure;
        }
      });

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'a-1',
            progress: 1,
            total: 5,
            outcome: AnalysisOutcomeFailed(
              value: AnalysisFailure.workerFailed,
            ),
          ),
        ),
      );
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationEnded(
            recordId: 'lib-1',
            runId: 'd-1',
            progress: 2,
            total: 5,
            outcome: DeduplicationOutcomeFailed(
              value: DeduplicationFailure.fingerprintingFailed,
            ),
          ),
        ),
      );

      expect(seenAnalysisFailure, AnalysisFailure.workerFailed);
      expect(seenDedupFailure, DeduplicationFailure.fingerprintingFailed);
    },
  );

  test(
    'cancelTask awaitResponse uses internal callId and applies CancelTaskResponse state',
    () async {
      final responses = StreamController<CancelTaskResponse>.broadcast(
        sync: true,
      );
      final failures = StreamController<RequestFailedResponse>.broadcast(
        sync: true,
      );
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      CancelTaskRequest? dispatched;
      final manager = LibraryManagerProvider(
        libraryTaskStates: states.stream,
        cancelTaskResponses: responses.stream,
        requestFailures: failures.stream,
        dispatchCancelRequest: (request) {
          dispatched = request;
          responses.add(
            CancelTaskResponse(
              recordId: 'lib-1',
              rType: CancelTaskType.analyzeAudioLibrary,
              callId: request.callId,
              state: const LibraryTaskStateAnalysisEnded(
                recordId: 'lib-1',
                runId: 'run-1',
                progress: 3,
                total: 10,
                outcome: AnalysisOutcomeCancelled(),
              ),
            ),
          );
        },
      );
      addTearDown(responses.close);
      addTearDown(failures.close);
      addTearDown(states.close);
      addTearDown(manager.dispose);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 3,
            total: 10,
          ),
        ),
      );

      final callerCallId = Uint64.fromBigInt(BigInt.from(909));
      await manager.cancelTask(
        'lib-1',
        CancelTaskType.analyzeAudioLibrary,
        callId: callerCallId,
      );

      expect(dispatched, isNotNull);
      expect(dispatched!.callId, isNotNull);
      expect(dispatched!.callId, isNot(callerCallId));
      expect(manager.getAnalyzeTaskProgress('lib-1')?.status, TaskStatus.cancelled);
    },
  );

  test(
    'cancelTask awaitResponse remaps RequestFailure callId back to caller callId',
    () async {
      final responses = StreamController<CancelTaskResponse>.broadcast(
        sync: true,
      );
      final failures = StreamController<RequestFailedResponse>.broadcast(
        sync: true,
      );
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      CancelTaskRequest? dispatched;
      final manager = LibraryManagerProvider(
        libraryTaskStates: states.stream,
        cancelTaskResponses: responses.stream,
        requestFailures: failures.stream,
        dispatchCancelRequest: (request) {
          dispatched = request;
          failures.add(
            RequestFailedResponse(
              request: 'CancelTaskRequest',
              callId: request.callId,
              kind: RequestErrorKind.internal,
              detail: 'Cancel rejected by hub',
            ),
          );
        },
      );
      addTearDown(responses.close);
      addTearDown(failures.close);
      addTearDown(states.close);
      addTearDown(manager.dispose);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 4,
            total: 10,
          ),
        ),
      );

      final callerCallId = Uint64.fromBigInt(BigInt.from(910));
      final feedbackFuture = manager.failureFeedback.first;
      await manager.cancelTask(
        'lib-1',
        CancelTaskType.analyzeAudioLibrary,
        callId: callerCallId,
      );

      final feedback = await feedbackFuture;
      expect(dispatched, isNotNull);
      expect(dispatched!.callId, isNot(callerCallId));
      expect(feedback.callId, callerCallId.toInt());
      expect(feedback.kind, RequestErrorKind.internal);
      expect(feedback.detail, 'Cancel rejected by hub');
      expect(manager.getAnalyzeTaskProgress('lib-1')?.status, TaskStatus.working);
    },
  );

  test(
    'deduplicateLibrary marks working synchronously to prevent double-tap reentrancy',
    () async {
      final settingCompleter = Completer<String?>();
      final dedupRequests = <DeduplicateAudioLibraryRequest>[];
      final manager = LibraryManagerProvider(
        readSetting: (key) => key == kDeduplicateThresholdKey
            ? Future.value('0.88')
            : settingCompleter.future,
        sendDeduplicateRequest: dedupRequests.add,
      );
      addTearDown(manager.dispose);

      final first = manager.deduplicateLibrary('lib-1');
      expect(
        manager.getDeduplicateTaskProgress('lib-1')?.status,
        TaskStatus.working,
      );
      expect(manager.hasActiveInitializationWork, isTrue);

      final second = manager.deduplicateLibrary('lib-1');
      settingCompleter.complete('battery');
      await Future.wait([first, second]);

      expect(dedupRequests, hasLength(1));
      expect(dedupRequests.single.workloadFactor, closeTo(0.25, 1e-6));
      expect(dedupRequests.single.similarityThreshold, closeTo(0.88, 1e-6));
    },
  );

  test(
    'failed analysis transitioning to cancelled or finished clears stale failure metadata',
    () async {
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final failures = StreamController<RequestFailedResponse>.broadcast(
        sync: true,
      );
      final manager = LibraryManagerProvider(
        readSetting: (_) async => null,
        sendAnalyzeRequest: (_) {},
        libraryTaskStates: states.stream,
        requestFailures: failures.stream,
      );
      addTearDown(states.close);
      addTearDown(failures.close);
      addTearDown(manager.dispose);

      // Start and fail via RequestFailedResponse so error + failure are set.
      final callId = Uint64.fromBigInt(BigInt.from(404));
      await manager.analyzeLibrary('lib-1', false, callId);
      failures.add(
        RequestFailedResponse(
          request: 'AnalyzeAudioLibraryRequest',
          callId: callId,
          kind: RequestErrorKind.conflict,
          detail: 'Already running',
        ),
      );
      var progress = manager.getAnalyzeTaskProgress('lib-1');
      expect(progress?.status, TaskStatus.failed);
      expect(progress?.error, 'Already running');
      expect(progress?.failure, isNotNull);

      // Fail via backend enum so analysisFailure is populated.
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 1,
            total: 5,
            outcome: AnalysisOutcomeFailed(
              value: AnalysisFailure.recommendationSyncFailed,
            ),
          ),
        ),
      );
      progress = manager.getAnalyzeTaskProgress('lib-1');
      expect(progress?.status, TaskStatus.failed);
      expect(progress?.analysisFailure, AnalysisFailure.recommendationSyncFailed);
      expect(progress?.error, isNull);
      expect(progress?.failure, isNull);

      // Transition from failed -> cancelled clears all stale failure metadata.
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 1,
            total: 5,
            outcome: AnalysisOutcomeCancelled(),
          ),
        ),
      );
      progress = manager.getAnalyzeTaskProgress('lib-1');
      expect(progress?.status, TaskStatus.cancelled);
      expect(progress?.error, isNull);
      expect(progress?.failure, isNull);
      expect(progress?.analysisFailure, isNull);

      // Fail again, then transition directly to finished.
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 2,
            total: 5,
            outcome: AnalysisOutcomeFailed(
              value: AnalysisFailure.workerFailed,
            ),
          ),
        ),
      );
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.analysisFailure,
        AnalysisFailure.workerFailed,
      );
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 5,
            total: 5,
            outcome: AnalysisOutcomeFinished(),
          ),
        ),
      );
      progress = manager.getAnalyzeTaskProgress('lib-1');
      expect(progress?.status, TaskStatus.finished);
      expect(progress?.error, isNull);
      expect(progress?.failure, isNull);
      expect(progress?.analysisFailure, isNull);
    },
  );

  test(
    'clearAll while cancelTask awaitResponse is in flight does not re-populate cleared state',
    () async {
      final responses = StreamController<CancelTaskResponse>.broadcast(
        sync: true,
      );
      final failures = StreamController<RequestFailedResponse>.broadcast(
        sync: true,
      );
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      CancelTaskRequest? dispatched;
      final manager = LibraryManagerProvider(
        libraryTaskStates: states.stream,
        cancelTaskResponses: responses.stream,
        requestFailures: failures.stream,
        dispatchCancelRequest: (request) => dispatched = request,
      );
      addTearDown(responses.close);
      addTearDown(failures.close);
      addTearDown(states.close);
      addTearDown(manager.dispose);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 3,
            total: 10,
          ),
        ),
      );

      final cancelFuture = manager.cancelTask(
        'lib-1',
        CancelTaskType.analyzeAudioLibrary,
      );
      expect(dispatched, isNotNull);

      manager.clearAll('lib-1');
      expect(manager.getAnalyzeTaskProgress('lib-1'), isNull);

      // Late CancelTaskResponse arrives after clearAll.
      responses.add(
        CancelTaskResponse(
          recordId: 'lib-1',
          rType: CancelTaskType.analyzeAudioLibrary,
          callId: dispatched!.callId,
          state: const LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 3,
            total: 10,
            outcome: AnalysisOutcomeCancelled(),
          ),
        ),
      );
      await cancelFuture;

      expect(manager.getAnalyzeTaskProgress('lib-1'), isNull);
    },
  );

  test(
    'external AnalysisRunning during settings await aborts analyzeLibrary without duplicate dispatch',
    () async {
      final settingCompleter = Completer<String?>();
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
      final manager = LibraryManagerProvider(
        readSetting: (_) => settingCompleter.future,
        sendAnalyzeRequest: analyzeRequests.add,
        libraryTaskStates: states.stream,
      );
      addTearDown(states.close);
      addTearDown(manager.dispose);

      final startFuture = manager.analyzeLibrary('lib-1', false);
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'external-run',
            progress: 2,
            total: 10,
          ),
        ),
      );
      settingCompleter.complete('balance');
      await startFuture;

      expect(analyzeRequests, isEmpty);
      expect(manager.getAnalyzeTaskProgress('lib-1')?.progress, 2);
      expect(manager.getAnalyzeTaskProgress('lib-1')?.status, TaskStatus.working);
    },
  );

  test(
    'external DeduplicationRunning during settings await aborts deduplicateLibrary without duplicate dispatch',
    () async {
      final settingCompleter = Completer<String?>();
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final dedupRequests = <DeduplicateAudioLibraryRequest>[];
      final manager = LibraryManagerProvider(
        readSetting: (key) => key == kDeduplicateThresholdKey
            ? Future.value('0.85')
            : settingCompleter.future,
        sendDeduplicateRequest: dedupRequests.add,
        libraryTaskStates: states.stream,
      );
      addTearDown(states.close);
      addTearDown(manager.dispose);

      final startFuture = manager.deduplicateLibrary('lib-1');
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateDeduplicationRunning(
            recordId: 'lib-1',
            runId: 'external-dedup',
            progress: 4,
            total: 12,
          ),
        ),
      );
      settingCompleter.complete('balance');
      await startFuture;

      expect(dedupRequests, isEmpty);
      expect(manager.getDeduplicateTaskProgress('lib-1')?.progress, 4);
      expect(
        manager.getDeduplicateTaskProgress('lib-1')?.status,
        TaskStatus.working,
      );
    },
  );

  test(
    'cancelTask dispatches CancelTaskRequest when external AnalysisRunning arrived during settings await',
    () async {
      final settingCompleter = Completer<String?>();
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final cancelResponses = StreamController<CancelTaskResponse>.broadcast(
        sync: true,
      );
      final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
      final cancelRequests = <CancelTaskRequest>[];
      final manager = LibraryManagerProvider(
        readSetting: (_) => settingCompleter.future,
        sendAnalyzeRequest: analyzeRequests.add,
        libraryTaskStates: states.stream,
        cancelTaskResponses: cancelResponses.stream,
        dispatchCancelRequest: (request) {
          cancelRequests.add(request);
          cancelResponses.add(
            CancelTaskResponse(
              recordId: 'lib-1',
              rType: CancelTaskType.analyzeAudioLibrary,
              callId: request.callId,
              state: const LibraryTaskStateAnalysisEnded(
                recordId: 'lib-1',
                runId: 'external-run',
                progress: 2,
                total: 10,
                outcome: AnalysisOutcomeCancelled(),
              ),
            ),
          );
        },
      );
      addTearDown(states.close);
      addTearDown(cancelResponses.close);
      addTearDown(manager.dispose);

      final startFuture = manager.analyzeLibrary('lib-1', false);
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'external-run',
            progress: 2,
            total: 10,
          ),
        ),
      );

      await manager.cancelTask('lib-1', CancelTaskType.analyzeAudioLibrary);
      expect(cancelRequests, hasLength(1));
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.cancelled,
      );

      settingCompleter.complete('balance');
      await startFuture;
      expect(analyzeRequests, isEmpty);
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.cancelled,
      );
    },
  );

  test(
    'readSetting error after external AnalysisRunning does not leak pending call or block cancelTask',
    () async {
      final settingCompleter = Completer<String?>();
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final cancelResponses = StreamController<CancelTaskResponse>.broadcast(
        sync: true,
      );
      final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
      final cancelRequests = <CancelTaskRequest>[];
      final manager = LibraryManagerProvider(
        readSetting: (_) => settingCompleter.future,
        sendAnalyzeRequest: analyzeRequests.add,
        libraryTaskStates: states.stream,
        cancelTaskResponses: cancelResponses.stream,
        dispatchCancelRequest: (request) {
          cancelRequests.add(request);
          cancelResponses.add(
            CancelTaskResponse(
              recordId: 'lib-1',
              rType: CancelTaskType.analyzeAudioLibrary,
              callId: request.callId,
              state: const LibraryTaskStateAnalysisEnded(
                recordId: 'lib-1',
                runId: 'external-run',
                progress: 3,
                total: 10,
                outcome: AnalysisOutcomeCancelled(),
              ),
            ),
          );
        },
      );
      addTearDown(states.close);
      addTearDown(cancelResponses.close);
      addTearDown(manager.dispose);

      final startFuture = manager.analyzeLibrary('lib-1', false);
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'external-run',
            progress: 3,
            total: 10,
          ),
        ),
      );
      settingCompleter.completeError(StateError('settings boom'));
      await startFuture;

      expect(analyzeRequests, isEmpty);
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.working,
      );
      expect(manager.getAnalyzeTaskProgress('lib-1')?.progress, 3);

      await manager.cancelTask('lib-1', CancelTaskType.analyzeAudioLibrary);
      expect(cancelRequests, hasLength(1));
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.cancelled,
      );
    },
  );

  test(
    'delayed CancelTaskResponse for run-1 does not overwrite newly started run-2 awaiting settings',
    () async {
      final secondSetting = Completer<String?>();
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final cancelResponses = StreamController<CancelTaskResponse>.broadcast(
        sync: true,
      );
      final failures = StreamController<RequestFailedResponse>.broadcast(
        sync: true,
      );
      final analyzeRequests = <AnalyzeAudioLibraryRequest>[];
      CancelTaskRequest? dispatched;
      final manager = LibraryManagerProvider(
        readSetting: (_) => secondSetting.future,
        sendAnalyzeRequest: analyzeRequests.add,
        libraryTaskStates: states.stream,
        cancelTaskResponses: cancelResponses.stream,
        requestFailures: failures.stream,
        dispatchCancelRequest: (request) => dispatched = request,
      );
      addTearDown(states.close);
      addTearDown(cancelResponses.close);
      addTearDown(failures.close);
      addTearDown(manager.dispose);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisRunning(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 4,
            total: 10,
          ),
        ),
      );

      final cancelFuture = manager.cancelTask(
        'lib-1',
        CancelTaskType.analyzeAudioLibrary,
      );
      expect(dispatched, isNotNull);

      // run-1 ends while CancelTaskResponse is still in flight, then run-2 starts
      // and is awaiting settings.
      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 4,
            total: 10,
            outcome: AnalysisOutcomeCancelled(),
          ),
        ),
      );
      final run2Future = manager.analyzeLibrary('lib-1', false);
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.working,
      );

      // Delayed CancelTaskResponse for run-1 arrives while run-2 is awaiting settings.
      cancelResponses.add(
        CancelTaskResponse(
          recordId: 'lib-1',
          rType: CancelTaskType.analyzeAudioLibrary,
          callId: dispatched!.callId,
          state: const LibraryTaskStateAnalysisEnded(
            recordId: 'lib-1',
            runId: 'run-1',
            progress: 4,
            total: 10,
            outcome: AnalysisOutcomeCancelled(),
          ),
        ),
      );
      await cancelFuture;

      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.working,
      );

      secondSetting.complete('balance');
      await run2Future;
      expect(analyzeRequests, hasLength(1));
      expect(
        manager.getAnalyzeTaskProgress('lib-1')?.status,
        TaskStatus.working,
      );
    },
  );
}
