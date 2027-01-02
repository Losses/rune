import 'dart:async';

import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../utils/l10n.dart';
import '../utils/platform.dart';
import '../utils/router/navigation.dart';
import '../screens/settings_library/widgets/progress_button.dart';
import '../bindings/bindings.dart';
import '../providers/library_manager.dart';
import '../providers/library_open_state.dart';
import '../providers/local_folder_picker.dart';
import '../utils/dialogs/information/confirm.dart';
import '../utils/dialogs/information/error.dart';
import '../utils/api/request_failure.dart';
import '../utils/api/call_id.dart';

Future<bool?> showCancelDialog(BuildContext context) {
  return $showModal<bool>(
    context,
    (context, $close) => ContentDialog(
      title: Text(S.of(context).cancelTaskTitle),
      content: Text(S.of(context).cancelTaskSubtitle),
      actions: [
        FilledButton(
          child: Text(S.of(context).cancelTask),
          onPressed: () {
            $close(true);
          },
        ),
        Button(
          child: Text(S.of(context).continueTask),
          onPressed: () => $close(false),
        ),
      ],
    ),
    dismissWithEsc: true,
    barrierDismissible: true,
  );
}

class LibraryTaskButton extends StatefulWidget {
  final String title;
  final String progressTitle;
  final Future<void> Function(LibraryManagerProvider, String, Uint64 callId)
  onPressedStart;
  final Future<void> Function(LibraryManagerProvider, String, Uint64 callId)?
  onContextMenu;
  final void Function(LibraryManagerProvider, String, Uint64 callId)
  onPressedCancel;
  final bool Function(bool, bool, bool) isTaskWorking;
  final double? progress;

  const LibraryTaskButton({
    required this.title,
    required this.progressTitle,
    required this.onPressedStart,
    required this.onPressedCancel,
    required this.isTaskWorking,
    required this.progress,
    this.onContextMenu,
    super.key,
  });

  @override
  State<LibraryTaskButton> createState() => _LibraryTaskButtonState();
}

class _LibraryTaskButtonState extends State<LibraryTaskButton> {
  static const int _maxPendingCallIds = 32;

  StreamSubscription<RequestFailure>? _failureSubscription;
  final Set<int> _pendingCallIds = {};

  @override
  void initState() {
    super.initState();
    _failureSubscription = context
        .read<LibraryManagerProvider?>()
        ?.failureFeedback
        .listen((failure) {
          if (!mounted ||
              failure.callId == null ||
              !_pendingCallIds.remove(failure.callId)) {
            return;
          }
          showErrorDialog(
            context: context,
            title: S.of(context).unavailable,
            errorMessage: requestFailureMessage(S.of(context), failure),
          );
        });
  }

  @override
  void dispose() {
    _failureSubscription?.cancel();
    _pendingCallIds.clear();
    super.dispose();
  }

  Uint64 _trackCallId() {
    final callId = nextCallId();
    _pendingCallIds.add(callId.toInt());
    while (_pendingCallIds.length > _maxPendingCallIds) {
      _pendingCallIds.remove(_pendingCallIds.first);
    }
    return callId;
  }

  void _startTask(
    LibraryManagerProvider libraryManager,
    String recordId,
    Future<void> Function(LibraryManagerProvider, String, Uint64 callId) start,
  ) {
    final callId = _trackCallId();
    unawaited(start(libraryManager, recordId, callId));
  }

  void _cancelTask(LibraryManagerProvider libraryManager, String recordId) {
    final callId = _trackCallId();
    widget.onPressedCancel(libraryManager, recordId, callId);
  }

  @override
  Widget build(BuildContext context) {
    final libraryPath = Provider.of<LibraryOpenStateProvider?>(
      context,
      listen: true,
    );
    final recordId = libraryPath?.openRecord?.recordId;

    if (libraryPath == null || !libraryPath.hasCatalog || recordId == null) {
      return Container();
    }

    final (
      hasManager,
      scanWorking,
      analyzeWorking,
      deduplicateWorking,
    ) = context.select<LibraryManagerProvider?, (bool, bool, bool, bool)>(
      (manager) => (
        manager != null,
        manager?.getScanTaskProgress(recordId)?.status == TaskStatus.working,
        manager?.getAnalyzeTaskProgress(recordId)?.status == TaskStatus.working,
        manager?.getDeduplicateTaskProgress(recordId)?.status ==
            TaskStatus.working,
      ),
    );

    if (!hasManager) {
      return Container();
    }

    final isWorking = scanWorking || analyzeWorking || deduplicateWorking;
    final isThisTaskWorking =
        isWorking &&
        widget.isTaskWorking(scanWorking, analyzeWorking, deduplicateWorking);

    return isThisTaskWorking
        ? ProgressButton(
            title: widget.progressTitle,
            onPressed: () {
              final manager = context.read<LibraryManagerProvider?>();
              if (manager != null) {
                _cancelTask(manager, recordId);
              }
            },
            progress: widget.progress,
            filled: false,
          )
        : GestureDetector(
            onSecondaryTapUp: isWorking || widget.onContextMenu == null
                ? null
                : (details) {
                    final manager = context.read<LibraryManagerProvider?>();
                    if (manager != null) {
                      _startTask(manager, recordId, widget.onContextMenu!);
                    }
                  },
            onLongPressEnd: isWorking || isDesktop
                ? null
                : (_) {
                    // Consume the hold so it cannot trigger a normal tap.
                    final onContextMenu = widget.onContextMenu;
                    final manager = context.read<LibraryManagerProvider?>();
                    if (onContextMenu != null && manager != null) {
                      _startTask(manager, recordId, onContextMenu);
                    }
                  },
            child: Button(
              onPressed: isWorking
                  ? null
                  : () {
                      final manager = context.read<LibraryManagerProvider?>();
                      if (manager != null) {
                        _startTask(manager, recordId, widget.onPressedStart);
                      }
                    },
              child: Text(widget.title),
            ),
          );
  }
}

class ScanLibraryButton extends StatelessWidget {
  final String? title;
  final void Function()? onFinished;

  const ScanLibraryButton({super.key, this.title, this.onFinished});

  @override
  Widget build(BuildContext context) {
    final recordId = Provider.of<LibraryOpenStateProvider?>(
      context,
    )?.openRecord?.recordId;
    final progress = context.select<LibraryManagerProvider?, double?>((
      manager,
    ) {
      if (manager == null || recordId == null) return null;
      final scanProgress = manager.getScanTaskProgress(recordId);
      return scanProgress == null
          ? null
          : _shareDone(scanProgress.progress, scanProgress.total);
    });

    Future<void> scan(
      LibraryManagerProvider libraryManager,
      String recordId,
      Uint64 callId, {
      bool force = false,
    }) async {
      libraryManager.scanLibrary(recordId, force: force, callId: callId);
      final status = await libraryManager.waitForScanToComplete(recordId);
      if (!context.mounted) return;

      if (status == TaskStatus.finished) {
        onFinished?.call();
      } else if (status == TaskStatus.failed) {
        final labels = S.of(context);
        final progress = libraryManager.getScanTaskProgress(recordId);
        if (progress?.failure?.callId == callId.toInt()) {
          return;
        }
        final error = progress?.errorMessage(labels) ?? labels.unknownError;
        final open = context.read<LibraryOpenStateProvider>().openRecord;
        final kind = open?.kind;
        if (open?.recordId == recordId &&
            kind is LibraryRecordKindSummaryLocal) {
          if (kind.path.startsWith('content://')) {
            if (progress?.scanFailure ==
                ScanFailure.documentFolderUnavailable) {
              if (await _restoreDocumentFolder(context, recordId, kind.path) &&
                  context.mounted) {
                await scan(libraryManager, recordId, callId, force: force);
              }
              return;
            }
          } else if (await _reviewEmptyLibraryCleanup(context, recordId)) {
            return;
          }
        }
        if (!context.mounted) return;
        await showErrorDialog(
          context: context,
          title: labels.scanLibrary,
          errorMessage: error,
        );
      }
    }

    return LibraryTaskButton(
      title: title ?? S.of(context).scan,
      progressTitle: S.of(context).scanning,
      progress: progress,
      onPressedCancel: (libraryManager, recordId, callId) async {
        final confirm = await showCancelDialog(context);
        if (!context.mounted) return;

        if (confirm == true) {
          libraryManager.cancelTask(
            recordId,
            CancelTaskType.scanAudioLibrary,
            callId: callId,
          );
        }
      },
      onPressedStart: scan,
      onContextMenu: (libraryManager, recordId, callId) =>
          scan(libraryManager, recordId, callId, force: true),
      isTaskWorking: (scanWorking, analyzeWorking, deduplicateWorking) =>
          scanWorking,
    );
  }
}

Future<bool> _restoreDocumentFolder(
  BuildContext context,
  String recordId,
  String path,
) async {
  final labels = S.of(context);
  final registry = context.read<LibraryOpenStateProvider>().registry;
  final generation = registry.openGeneration;
  bool stillOpen() =>
      context.mounted &&
      !registry.isOpening &&
      registry.openRecordId == recordId &&
      registry.openGeneration == generation;
  final pick = await showConfirmDialog(
    context: context,
    title: labels.scanLibrary,
    subtitle: labels.restoreDocumentFolderAccess,
    yesLabel: labels.pickDirectory,
    noLabel: labels.close,
  );
  if (pick != true || !context.mounted || !stillOpen()) return false;
  try {
    final selected = await context
        .read<LocalFolderPickerProvider>()
        .pickRecoveryFolder(context, path);
    if (selected == null || !context.mounted || !stillOpen()) return false;
    final folder = _documentTreeRoot(path);
    if (folder != null && folder == _documentTreeRoot(selected.uri)) {
      await selected.persistAccess?.call();
      return stillOpen();
    }
    await showErrorDialog(
      context: context,
      title: labels.pickDirectory,
      errorMessage: labels.selectOriginalLibraryFolder,
    );
  } on Exception {
    if (!context.mounted || !stillOpen()) return false;
    await showErrorDialog(
      context: context,
      title: labels.pickDirectory,
      errorMessage: labels.documentFolderUnavailable,
    );
  }
  return false;
}

// Android grants the tree URI; its picker can return the root document within
// that tree. A child document and a folder from another provider stay distinct.
(String, String)? _documentTreeRoot(String path) {
  final uri = Uri.tryParse(path);
  if (uri == null || uri.scheme != 'content' || uri.authority.isEmpty) {
    return null;
  }
  return switch (uri.pathSegments) {
    ['tree', final id] => (uri.authority, id),
    ['tree', final id, 'document', final document] when document == id => (
      uri.authority,
      id,
    ),
    _ => null,
  };
}

Future<bool> _reviewEmptyLibraryCleanup(
  BuildContext context,
  String recordId,
) async {
  bool stillOpen() =>
      context.mounted &&
      context.read<LibraryOpenStateProvider>().openRecord?.recordId == recordId;

  if (!stillOpen()) return true;
  final manager = context.read<LibraryManagerProvider>();
  final EmptyLibraryCleanupProposal? preview;
  try {
    preview = (await manager.requestEmptyLibraryCleanup(recordId)).proposal;
  } on TimeoutException {
    return false;
  } on RequestFailure {
    return false;
  }
  if (!context.mounted || !stillOpen()) return true;
  if (preview == null) return false;
  final labels = S.of(context);
  final confirmed = await showConfirmDialog(
    context: context,
    title: labels.emptyLibraryCleanupTitle,
    subtitle: labels.emptyLibraryCleanupExplanation(preview.count),
    yesLabel: labels.emptyLibraryCleanupRemove,
    noLabel: labels.emptyLibraryCleanupKeep,
  );
  if (confirmed != true || !stillOpen()) return true;
  try {
    final result = await manager.requestEmptyLibraryCleanup(
      recordId,
      confirmation: preview,
    );
    if (!result.removed && context.mounted && stillOpen()) {
      await showErrorDialog(
        context: context,
        title: labels.emptyLibraryCleanupTitle,
        errorMessage: labels.emptyLibraryCleanupChanged,
      );
    }
  } on TimeoutException {
    if (!context.mounted || !stillOpen()) return true;
    await showErrorDialog(
      context: context,
      title: labels.emptyLibraryCleanupTitle,
      errorMessage: labels.emptyLibraryCleanupOutcomeUnknown,
    );
  } on RequestFailure catch (failure) {
    if (!context.mounted || !stillOpen()) return true;
    await showErrorDialog(
      context: context,
      title: labels.emptyLibraryCleanupTitle,
      errorMessage: requestFailureMessage(labels, failure),
    );
  }
  return true;
}

/// The share of a library task that is done, for its progress ring. A task reports a total of
/// zero until it has counted its work, so the ring stays indeterminate until then.
double? _shareDone(int progress, int total) =>
    total > 0 ? progress / total : null;

class AnalyzeLibraryButton extends StatelessWidget {
  final String? title;
  final void Function()? onFinished;

  const AnalyzeLibraryButton({super.key, this.title, this.onFinished});

  @override
  Widget build(BuildContext context) {
    final recordId = Provider.of<LibraryOpenStateProvider?>(
      context,
    )?.openRecord?.recordId;
    final progress = context.select<LibraryManagerProvider?, double?>((
      manager,
    ) {
      if (manager == null || recordId == null) return null;
      final analyzeProgress = manager.getAnalyzeTaskProgress(recordId);
      return analyzeProgress == null
          ? null
          : _shareDone(analyzeProgress.progress, analyzeProgress.total);
    });

    return LibraryTaskButton(
      title: title ?? S.of(context).analyze,
      progressTitle: S.of(context).analyzing,
      onPressedCancel: (libraryManager, recordId, callId) async {
        final confirm = await showCancelDialog(context);
        if (!context.mounted) return;

        if (confirm == true) {
          libraryManager.cancelTask(
            recordId,
            CancelTaskType.analyzeAudioLibrary,
            callId: callId,
          );
        }
      },
      onPressedStart: (libraryManager, recordId, callId) async {
        await libraryManager.analyzeLibrary(recordId, false, callId);
        await libraryManager.waitForAnalyzeToComplete(recordId);
        if (!context.mounted) return;

        final progress = libraryManager.getAnalyzeTaskProgress(recordId);
        if (progress?.status == TaskStatus.finished) {
          onFinished?.call();
        } else if (progress?.status == TaskStatus.failed &&
            progress?.failure?.callId != callId.toInt()) {
          final labels = S.of(context);
          await showErrorDialog(
            context: context,
            title: labels.analyze,
            errorMessage: progress?.errorMessage(labels) ?? labels.unknownError,
          );
        }
      },
      isTaskWorking: (scanWorking, analyzeWorking, deduplicateWorking) =>
          analyzeWorking,
      progress: progress,
    );
  }
}

class DeduplicateLibraryButton extends StatelessWidget {
  final String? title;
  final void Function()? onFinished;

  const DeduplicateLibraryButton({super.key, this.title, this.onFinished});

  @override
  Widget build(BuildContext context) {
    final recordId = Provider.of<LibraryOpenStateProvider?>(
      context,
    )?.openRecord?.recordId;
    final progress = context.select<LibraryManagerProvider?, double?>((
      manager,
    ) {
      if (manager == null || recordId == null) return null;
      final deduplicateProgress = manager.getDeduplicateTaskProgress(recordId);
      return deduplicateProgress == null
          ? null
          : _shareDone(deduplicateProgress.progress, deduplicateProgress.total);
    });

    return LibraryTaskButton(
      title: title ?? S.of(context).deduplicate,
      progressTitle: S.of(context).deduplicating,
      onPressedCancel: (libraryManager, recordId, callId) async {
        final confirm = await showCancelDialog(context);
        if (!context.mounted) return;

        if (confirm == true) {
          libraryManager.cancelTask(
            recordId,
            CancelTaskType.deduplicateAudioLibrary,
            callId: callId,
          );
        }
      },
      onPressedStart: (libraryManager, recordId, callId) async {
        await libraryManager.deduplicateLibrary(recordId, callId: callId);
        await libraryManager.waitForDeduplicateToComplete(recordId);
        if (!context.mounted) return;

        final progress = libraryManager.getDeduplicateTaskProgress(recordId);
        if (progress?.status == TaskStatus.finished) {
          onFinished?.call();
        } else if (progress?.status == TaskStatus.failed &&
            progress?.failure?.callId != callId.toInt()) {
          final labels = S.of(context);
          await showErrorDialog(
            context: context,
            title: labels.deduplicate,
            errorMessage: progress?.errorMessage(labels) ?? labels.unknownError,
          );
        }
      },
      isTaskWorking: (scanWorking, analyzeWorking, deduplicateWorking) =>
          deduplicateWorking,
      progress: progress,
    );
  }
}
