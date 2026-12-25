import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../providers/visualizer_scenes.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/pointer_adaptive_reorderable_list.dart';

Future<void> showVisualizerScenesDialog(BuildContext context) async {
  await $showModal<void>(
    context,
    (context, close) => _VisualizerScenesDialog(onClose: () => close(null)),
    contentScrolls: true,
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class _VisualizerScenesDialog extends StatelessWidget {
  const _VisualizerScenesDialog({required this.onClose});

  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final provider = context.watch<VisualizerScenesProvider>();
    final scenes = provider.arrangedScenes;
    final enabledCount = scenes.where((scene) => scene.enabled).length;

    return ContentDialog(
      title: Text(s.visualizerScenes),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 420),
        child: SingleChildScrollView(
          child: SizedBox(
            width: double.maxFinite,
            child: PointerAdaptiveReorderableList(
              onReorder: provider.reorder,
              children: [
                for (final scene in scenes)
                  Padding(
                    key: ValueKey(scene.path),
                    padding: const EdgeInsets.symmetric(vertical: 4),
                    child: Row(
                      children: [
                        Expanded(
                          child: Align(
                            alignment: Alignment.centerLeft,
                            child: Checkbox(
                              content: Text(
                                scene.isCoverWall ? s.coverWall : scene.name,
                                overflow: TextOverflow.ellipsis,
                              ),
                              checked: scene.enabled,
                              onChanged: scene.enabled && enabledCount <= 1
                                  ? null
                                  : (checked) {
                                      if (checked != null) {
                                        provider.setEnabled(
                                          scene.path,
                                          checked,
                                        );
                                      }
                                    },
                            ),
                          ),
                        ),
                        Icon(
                          Symbols.drag_indicator,
                          size: 18,
                          color: theme.resources.textFillColorSecondary,
                        ),
                      ],
                    ),
                  ),
              ],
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
