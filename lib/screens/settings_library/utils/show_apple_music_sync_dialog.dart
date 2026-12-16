import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../providers/library_manager.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../widgets/apple_music_sync_mixes_toggle.dart';

/// Asks the user to confirm a sync of the Apple Music library of the record
/// [recordId], whose record says [recorded] of syncing Rune's mixes, after
/// telling what it does and letting them choose whether it syncs the mixes
/// ([onMixesChanged] saves the choice as it is made). True when the user
/// starts the sync, which is not offered while the choice is being saved, so
/// what the sync reads is what was chosen.
Future<bool?> showAppleMusicSyncDialog(
  BuildContext context, {
  required String recordId,
  required bool? recorded,
  required ValueChanged<bool> onMixesChanged,
}) {
  return $showModal<bool>(
    context,
    (context, $close) => ContentDialog(
      title: Text(S.of(context).syncNow),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            S.of(context).appleMusicSyncConfirmDescription,
            style: const TextStyle(height: 1.4),
          ),
          const SizedBox(height: 16),
          AppleMusicSyncMixesToggle(
            libraryId: recordId,
            recorded: recorded,
            onChanged: onMixesChanged,
          ),
        ],
      ),
      actions: [
        Builder(
          builder: (context) {
            final saving = context.select<LibraryManagerProvider, bool>(
              (libraryManager) =>
                  libraryManager.isSavingAppleMusicSyncMixes(recordId),
            );
            return FilledButton(
              onPressed: saving ? null : () => $close(true),
              child: Text(S.of(context).appleMusicSyncStart),
            );
          },
        ),
        Button(
          child: Text(S.of(context).cancel),
          onPressed: () => $close(false),
        ),
      ],
    ),
    dismissWithEsc: true,
    barrierDismissible: true,
  );
}
