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
    final typography = theme.typography;
    final labels = S.of(context);

    final libraryPath = Provider.of<LibraryOpenStateProvider>(context);
    final libraryManager = Provider.of<LibraryManagerProvider>(context);

    final recordId = libraryPath.openRecord?.recordId;
    final progress = libraryManager.getScanTaskProgress(recordId);
    final peerSync = libraryManager.getPeerInitialSync(recordId);
    final peerProgress = peerSync == null
        ? null
        : libraryManager.getPeerSyncProgress(peerSync.libraryId);
    final peerFraction = peerProgress?.fraction;
    final peerTotal = peerProgress?.total;

    final count = progress?.progress ?? 0;

    // A freshly added replica shows its initial metadata sync here. It can be
    // left at any time: the sync keeps running in the background.
    void openAnyway() {
      libraryManager.cancelPeerInitialSync(recordId ?? '');
      if ($hasLibraryNavigator) {
        $replace('/library');
      } else {
        $$replace('/library');
      }
    }

    void leave() {
      libraryManager.cancelPeerInitialSync(recordId ?? '');
      if ($hasLibraryNavigator) {
        $replace('/library');
      } else {
        $$replace('/');
      }
    }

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
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              crossAxisAlignment: CrossAxisAlignment.center,
              children: [
                if (peerSync != null &&
                    (peerSync.retrying ||
                        peerSync.status == TaskStatus.failed ||
                        peerSync.status == TaskStatus.cancelled)) ...[
                  // The hub retries the pass by itself; the page only offers
                  // to leave it.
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
                        onPressed: openAnyway,
                        child: Text(S.of(context).openSharedLibrary),
                      ),
                      const SizedBox(width: 12),
                      Button(
                        onPressed: leave,
                        child: Text(S.of(context).cancel),
                      ),
                    ],
                  ),
                ] else if (peerSync != null) ...[
                  Text(
                    S.of(context).thisMightTakeAFewMinutes,
                    style: typography.title?.apply(
                      fontWeightDelta: -20,
                      color: Colors.white,
                    ),
                    textAlign: TextAlign.center,
                  ),
                  const SizedBox(height: 12),
                  Row(
                    mainAxisAlignment: MainAxisAlignment.center,
                    children: [
                      SizedBox(
                        width: 20,
                        height: 20,
                        child: ProgressRing(
                          value: peerFraction == null
                              ? null
                              : peerFraction * 100,
                        ),
                      ),
                      const SizedBox(width: 12),
                      Text(
                        peerProgress == null
                            ? S.of(context).syncing
                            : peerTotal != null
                            ? S.of(context).peerMetadataSyncProgress(
                                peerProgress.applied,
                                peerTotal,
                              )
                            : S.of(context).peerMetadataSyncApplied(
                                peerProgress.applied,
                              ),
                        style: typography.bodyLarge?.apply(
                          color: Colors.white,
                          fontWeightDelta: -50,
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 12),
                  Button(
                    onPressed: openAnyway,
                    child: Text(S.of(context).openSharedLibrary),
                  ),
                ] else if (progress?.status == TaskStatus.failed ||
                    progress?.status == TaskStatus.cancelled) ...[
                  Text(
                    progress?.failure != null
                        ? requestFailureMessage(
                            S.of(context),
                            progress!.failure!,
                          )
                        : labels.error(progress?.errorMessage(labels) ?? ''),
                  ),
                  const SizedBox(height: 12),
                  Row(
                    mainAxisAlignment: MainAxisAlignment.center,
                    children: [
                      FilledButton(
                        onPressed: () => libraryManager.scanLibrary(
                          recordId ?? '',
                          isInitializeTask: true,
                        ),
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
                ] else ...[
                  Text(
                    S.of(context).thisMightTakeAFewMinutes,
                    style: typography.title?.apply(
                      fontWeightDelta: -20,
                      color: Colors.white,
                    ),
                    textAlign: TextAlign.center,
                  ),
                  const SizedBox(height: 12),
                  AnimatedFlipCounter(
                    value: count,
                    duration: const Duration(milliseconds: 400),
                    curve: Curves.easeInOut,
                    suffix: switch (progress?.phase) {
                      ScanTaskPhase.reconcileLibrary =>
                        S.of(context).tracksIndexedReconciling(count),
                      ScanTaskPhase.scanCoverArts || null =>
                        S.of(context).albumCoversCollected(count),
                      ScanTaskPhase.indexFiles =>
                        S.of(context).tracksFound(count),
                    },
                    textStyle: typography.bodyLarge?.apply(
                      color: Colors.white,
                      fontWeightDelta: -50,
                    ),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}
