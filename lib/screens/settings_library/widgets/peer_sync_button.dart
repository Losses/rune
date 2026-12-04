import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../providers/library_manager.dart';
import '../../../utils/l10n.dart';

import 'progress_button.dart';

/// Shows a replica library's ongoing metadata sync the way the scan button
/// shows a running scan. An idle replica shows nothing: its sync runs in the
/// background and cannot be started from here.
class PeerSyncButton extends StatelessWidget {
  const PeerSyncButton({super.key, required this.libraryId});

  final String libraryId;

  @override
  Widget build(BuildContext context) {
    final syncing = context.select<LibraryManagerProvider, bool>(
      (libraryManager) => libraryManager.isPeerSyncing(libraryId),
    );
    if (!syncing) return const SizedBox.shrink();
    final fraction = context.select<LibraryManagerProvider, double?>(
      (libraryManager) =>
          libraryManager.getPeerSyncProgress(libraryId)?.fraction,
    );
    // The hub retries the sync by itself, so the running state offers nothing
    // to press.
    return ProgressButton(
      title: S.of(context).syncing,
      onPressed: null,
      progress: fraction,
      filled: false,
    );
  }
}
