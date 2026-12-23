import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../providers/playback_controller.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/playback_controller/constants/controller_items.dart';
import '../../../widgets/pointer_adaptive_reorderable_list.dart';

Future<void> showMediaControllerDialog(BuildContext context) async {
  await $showModal<void>(
    context,
    (context, close) => _MediaControllerDialog(onClose: () => close(null)),
    contentScrolls: true,
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class _MediaControllerDialog extends StatelessWidget {
  const _MediaControllerDialog({required this.onClose});

  final VoidCallback onClose;

  IconData _entryIcon(BuildContext context, ControllerEntry item) {
    // Avoid subscribing to VolumeProvider through the volume entry's icon builder.
    if (item.id == 'volume') {
      return Symbols.volume_up;
    }
    return item.icon(context);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final playbackController = context.watch<PlaybackControllerProvider>();
    final entries = playbackController.availableEntries(context);

    return ContentDialog(
      title: Text(s.controller),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 420),
        child: SingleChildScrollView(
          child: SizedBox(
            width: double.maxFinite,
            child: PointerAdaptiveReorderableList(
              onReorder: (oldIndex, newIndex) =>
                  playbackController.reorderShown(entries, oldIndex, newIndex),
              children: entries
                  .map(
                    (item) => item.id == 'hidden'
                        ? Padding(
                            key: const ValueKey('hidden'),
                            padding: const EdgeInsets.symmetric(
                              vertical: 12,
                              horizontal: 4,
                            ),
                            child: Row(
                              children: [
                                Expanded(
                                  child: Container(
                                    height: 1,
                                    color: theme.inactiveColor.withAlpha(40),
                                  ),
                                ),
                                Padding(
                                  padding: const EdgeInsets.symmetric(
                                    horizontal: 16,
                                  ),
                                  child: Text(
                                    s.actionMenu,
                                    style: theme.typography.caption?.copyWith(
                                      color: theme.inactiveColor.withAlpha(160),
                                    ),
                                  ),
                                ),
                                Expanded(
                                  child: Container(
                                    height: 1,
                                    color: theme.inactiveColor.withAlpha(40),
                                  ),
                                ),
                              ],
                            ),
                          )
                        : Padding(
                            key: ValueKey(item.id),
                            padding: const EdgeInsets.symmetric(vertical: 4),
                            child: Container(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 10,
                                vertical: 8,
                              ),
                              decoration: BoxDecoration(
                                color: theme.resources.cardBackgroundFillColorDefault,
                                borderRadius: BorderRadius.circular(4),
                                border: Border.all(
                                  color: theme.resources.cardStrokeColorDefault,
                                ),
                              ),
                              child: Row(
                                children: [
                                  Icon(
                                    _entryIcon(context, item),
                                    size: 18,
                                  ),
                                  const SizedBox(width: 10),
                                  Expanded(
                                    child: Column(
                                      crossAxisAlignment:
                                          CrossAxisAlignment.start,
                                      mainAxisSize: MainAxisSize.min,
                                      children: [
                                        Text(
                                          item.titleBuilder(context),
                                          maxLines: 1,
                                          overflow: TextOverflow.ellipsis,
                                        ),
                                        Text(
                                          item.subtitleBuilder(context),
                                          maxLines: 2,
                                          overflow: TextOverflow.ellipsis,
                                          style: theme.typography.caption
                                              ?.copyWith(
                                            color: theme
                                                .resources
                                                .textFillColorSecondary,
                                          ),
                                        ),
                                      ],
                                    ),
                                  ),
                                  const SizedBox(width: 8),
                                  Icon(
                                    Symbols.drag_indicator,
                                    size: 18,
                                    color:
                                        theme.resources.textFillColorSecondary,
                                  ),
                                ],
                              ),
                            ),
                          ),
                  )
                  .toList(),
            ),
          ),
        ),
      ),
      actions: [
        Button(
          onPressed: onClose,
          child: Text(s.close),
        ),
      ],
    );
  }
}
