import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../providers/library_manager.dart';
import '../../../providers/library_registry.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../widgets/apple_music_sync_mixes_toggle.dart';

/// Asks the user to confirm a sync of the Apple Music library of the record
/// [recordId], after telling what it does and letting them choose whether it
/// syncs the mixes ([onMixesChanged] saves the choice as it is made, with what
/// the record says of it at that moment). The dialog follows the record while
/// it is open, as when a save that timed out is told by the registry. True when the user
/// starts the sync, which is not offered while the choice is being saved, so
/// what the sync reads is what was chosen.
Future<bool?> showAppleMusicSyncDialog(
  BuildContext context, {
  required String recordId,
  required void Function(bool enabled, bool? recorded) onMixesChanged,
}) {
  return $showModal<bool>(
    context,
    (context, $close) => ContentDialog(
      title: Text(S.of(context).syncNow),
      content: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              S.of(context).appleMusicSyncConfirmDescription,
              style: const TextStyle(height: 1.4),
            ),
            const SizedBox(height: 16),
            Builder(
              builder: (context) {
                final recorded = context.select<LibraryRegistryProvider, bool?>(
                  (registry) {
                    for (final record in registry.records) {
                      if (record.recordId == recordId) return record.syncMixes;
                    }
                    return null;
                  },
                );
                return AppleMusicSyncMixesToggle(
                  libraryId: recordId,
                  recorded: recorded,
                  onChanged: (enabled) => onMixesChanged(enabled, recorded),
                );
              },
            ),
          ],
        ),
      ),
      actions: [
        Builder(
          builder: (context) {
            final saving = context.select<LibraryManagerProvider, bool>(
              (libraryManager) =>
                  libraryManager.isSavingAppleMusicSyncMixes(recordId),
            );
            return FilledButton(
              onPressed: saving
                  ? null
                  : () {
                      if (context
                          .read<LibraryManagerProvider>()
                          .isSavingAppleMusicSyncMixes(recordId)) {
                        return;
                      }
                      $close(true);
                    },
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
    contentScrolls: true,
    barrierDismissible: true,
  );
}
