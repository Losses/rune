import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../providers/library_manager.dart';
import '../../../utils/l10n.dart';

/// Chooses whether a sync of an Apple Music library appends the catalog songs
/// of Rune's mixes to the user's Apple Music. It is off until the user turns it
/// on, and cannot be changed while the choice is saved or the library syncs.
class AppleMusicSyncMixesToggle extends StatelessWidget {
  const AppleMusicSyncMixesToggle({
    super.key,
    required this.libraryId,
    required this.recorded,
    required this.onChanged,
  });

  final String libraryId;

  /// What the library's record says, if anything.
  final bool? recorded;

  final ValueChanged<bool> onChanged;

  @override
  Widget build(BuildContext context) {
    final (checked, busy) = context
        .select<LibraryManagerProvider, (bool, bool)>(
          (libraryManager) => (
            libraryManager.appleMusicSyncMixes(libraryId, recorded),
            libraryManager.isSavingAppleMusicSyncMixes(libraryId) ||
                libraryManager.isAppleMusicSyncing(libraryId),
          ),
        );
    final s = S.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        ToggleSwitch(
          checked: checked,
          onChanged: busy ? null : onChanged,
          content: Flexible(child: Text(s.appleMusicSyncMixes)),
        ),
        const SizedBox(height: 4),
        Text(
          s.appleMusicSyncMixesDescription,
          style: FluentTheme.of(context).typography.caption,
        ),
      ],
    );
  }
}
