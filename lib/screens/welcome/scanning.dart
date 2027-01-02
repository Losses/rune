import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:mesh_gradient/mesh_gradient.dart';
import 'package:animated_flip_counter/animated_flip_counter.dart';

import '../../utils/color_brightness.dart';
import '../../providers/library_open_state.dart';
import '../../providers/library_manager.dart';
import '../../bindings/bindings.dart';
import '../../utils/l10n.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/status_bar_style.dart';

class ScanningPage extends StatefulWidget {
  const ScanningPage({super.key});

  @override
  State<ScanningPage> createState() => _ScanningPageState();
}

class _ScanningPageState extends State<ScanningPage>
    with SingleTickerProviderStateMixin {
  late final AnimatedMeshGradientController _animationController =
      AnimatedMeshGradientController();

  @override
  void initState() {
    super.initState();
    _animationController.start();
  }

  @override
  void dispose() {
    _animationController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final recordId = context.select<LibraryOpenStateProvider, String?>(
      (state) => state.openRecord?.recordId,
    );

    return AnimatedMeshGradient(
      colors: [
        theme.accentColor.darker.darken(0.1),
        theme.accentColor.darker.darken(0.2),
        theme.accentColor.darker.darken(0.3),
        theme.accentColor.darker.darken(0.4),
      ],
      options: AnimatedMeshGradientOptions(),
      controller: _animationController,
      // The page's background is dark in both themes.
      child: StatusBarStyle(
        brightness: Brightness.dark,
        child: SizedBox.expand(
          child: SafeArea(
            bottom: false,
            child: _ScanningBody(recordId: recordId),
          ),
        ),
      ),
    );
  }
}

enum _ScanningViewMode {
  peerRetrying,
  peerWorking,
  scanFailedOrCancelled,
  scanning,
}

class _ScanningBody extends StatelessWidget {
  const _ScanningBody({required this.recordId});

  final String? recordId;

  void _openAnyway(BuildContext context) {
    context.read<LibraryManagerProvider>().cancelPeerInitialSync(
      recordId ?? '',
    );
    if ($hasLibraryNavigator) {
      $replace('/library');
    } else {
      $$replace('/library');
    }
  }

  void _leave(BuildContext context) {
    context.read<LibraryManagerProvider>().cancelPeerInitialSync(
      recordId ?? '',
    );
    if ($hasLibraryNavigator) {
      $replace('/library');
    } else {
      $$replace('/');
    }
  }

  @override
  Widget build(BuildContext context) {
    final mode = context.select<LibraryManagerProvider, _ScanningViewMode>((
      manager,
    ) {
      final peerSync = manager.getPeerInitialSync(recordId);
      if (peerSync != null) {
        if (peerSync.retrying ||
            peerSync.status == TaskStatus.failed ||
            peerSync.status == TaskStatus.cancelled) {
          return _ScanningViewMode.peerRetrying;
        }
        return _ScanningViewMode.peerWorking;
      }
      final status = manager.getScanTaskProgress(recordId)?.status;
      if (status == TaskStatus.failed || status == TaskStatus.cancelled) {
        return _ScanningViewMode.scanFailedOrCancelled;
      }
      return _ScanningViewMode.scanning;
    });

    final typography = FluentTheme.of(context).typography;

    return Column(
      mainAxisAlignment: MainAxisAlignment.center,
      crossAxisAlignment: CrossAxisAlignment.center,
      children: switch (mode) {
        _ScanningViewMode.peerRetrying => [
          // The hub retries the pass by itself; the page only offers to leave
          // it.
          Text(
            S.of(context).peerMetadataSyncRetrying,
            style: const TextStyle(color: Colors.white, height: 1.4),
            textAlign: TextAlign.center,
          ),
          const SizedBox(height: 12),
          Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              FilledButton(
                onPressed: () => _openAnyway(context),
                child: Text(S.of(context).openSharedLibrary),
              ),
              const SizedBox(width: 12),
              Button(
                onPressed: () => _leave(context),
                child: Text(S.of(context).cancel),
              ),
            ],
          ),
        ],
        _ScanningViewMode.peerWorking => [
          Text(
            S.of(context).thisMightTakeAFewMinutes,
            style: typography.title?.apply(
              fontWeightDelta: -20,
              color: Colors.white,
            ),
            textAlign: TextAlign.center,
          ),
          const SizedBox(height: 12),
          _PeerSyncProgressRow(recordId: recordId),
          const SizedBox(height: 12),
          Button(
            onPressed: () => _openAnyway(context),
            child: Text(S.of(context).openSharedLibrary),
          ),
        ],
        _ScanningViewMode.scanFailedOrCancelled => [
          _ScanFailureText(recordId: recordId),
          const SizedBox(height: 12),
          Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              FilledButton(
                onPressed: () => context
                    .read<LibraryManagerProvider>()
                    .scanLibrary(recordId ?? '', isInitializeTask: true),
                child: Text(S.of(context).scan),
              ),
              const SizedBox(width: 12),
              Button(
                onPressed: () => $hasLibraryNavigator
                    ? $replace('/library')
                    : $$replace('/'),
                child: Text(S.of(context).cancel),
              ),
            ],
          ),
        ],
        _ScanningViewMode.scanning => [
          Text(
            S.of(context).thisMightTakeAFewMinutes,
            style: typography.title?.apply(
              fontWeightDelta: -20,
              color: Colors.white,
            ),
            textAlign: TextAlign.center,
          ),
          const SizedBox(height: 12),
          _ScanProgressCounter(recordId: recordId),
        ],
      },
    );
  }
}

class _PeerSyncProgressRow extends StatelessWidget {
  const _PeerSyncProgressRow({required this.recordId});

  final String? recordId;

  @override
  Widget build(BuildContext context) {
    final typography = FluentTheme.of(context).typography;
    final peerState = context
        .select<
          LibraryManagerProvider,
          ({int? applied, int? total, double? fraction})
        >((manager) {
          final peerSync = manager.getPeerInitialSync(recordId);
          final peerProgress = peerSync == null
              ? null
              : manager.getPeerSyncProgress(peerSync.libraryId);
          return (
            applied: peerProgress?.applied,
            total: peerProgress?.total,
            fraction: peerProgress?.fraction,
          );
        });

    return Row(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [
        SizedBox(
          width: 20,
          height: 20,
          child: ProgressRing(
            value: peerState.fraction == null
                ? null
                : peerState.fraction! * 100,
          ),
        ),
        const SizedBox(width: 12),
        Text(
          peerState.applied == null
              ? S.of(context).syncing
              : peerState.total != null
              ? S
                    .of(context)
                    .peerMetadataSyncProgress(
                      peerState.applied!,
                      peerState.total!,
                    )
              : S.of(context).peerMetadataSyncApplied(peerState.applied!),
          style: typography.bodyLarge?.apply(
            color: Colors.white,
            fontWeightDelta: -50,
          ),
        ),
      ],
    );
  }
}

class _ScanFailureText extends StatelessWidget {
  const _ScanFailureText({required this.recordId});

  final String? recordId;

  @override
  Widget build(BuildContext context) {
    final state = context
        .select<
          LibraryManagerProvider,
          ({String? error, RequestFailure? failure, ScanFailure? scanFailure})
        >((manager) {
          final progress = manager.getScanTaskProgress(recordId);
          return (
            error: progress?.error,
            failure: progress?.failure,
            scanFailure: progress?.scanFailure,
          );
        });
    final labels = S.of(context);
    final message = state.failure != null
        ? requestFailureMessage(labels, state.failure!)
        : labels.error(
            state.scanFailure == ScanFailure.documentFolderUnavailable
                ? labels.documentFolderUnavailable
                : (state.error ?? ''),
          );
    return Text(message);
  }
}

class _ScanProgressCounter extends StatelessWidget {
  const _ScanProgressCounter({required this.recordId});

  final String? recordId;

  @override
  Widget build(BuildContext context) {
    final typography = FluentTheme.of(context).typography;
    final state = context
        .select<LibraryManagerProvider, ({int count, ScanTaskPhase? phase})>((
          manager,
        ) {
          final progress = manager.getScanTaskProgress(recordId);
          return (count: progress?.progress ?? 0, phase: progress?.phase);
        });

    return AnimatedFlipCounter(
      value: state.count,
      duration: const Duration(milliseconds: 400),
      curve: Curves.easeInOut,
      suffix: switch (state.phase) {
        ScanTaskPhase.reconcileLibrary =>
          S.of(context).tracksIndexedReconciling(state.count),
        ScanTaskPhase.scanCoverArts || null =>
          S.of(context).albumCoversCollected(state.count),
        ScanTaskPhase.indexFiles => S.of(context).tracksFound(state.count),
      },
      textStyle: typography.bodyLarge?.apply(
        color: Colors.white,
        fontWeightDelta: -50,
      ),
    );
  }
}
