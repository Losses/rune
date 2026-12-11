import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../providers/visualizer_scenes.dart';
import '../../../utils/l10n.dart';
import '../../../utils/visualizer_supported.dart';
import '../../../widgets/pointer_adaptive_reorderable_list.dart';
import '../../../widgets/settings/settings_block_title.dart';

/// The scenes of the visualizer: check the ones the menu offers, and drag them
/// into the order "next" goes through. The scene stays when the song changes.
/// The last checked scene cannot be unchecked. Without a GPU for the scenes
/// (or until it is known) the section is left out, as the visualizer is.
class VisualizerScenesSetting extends StatefulWidget {
  const VisualizerScenesSetting({super.key});

  @override
  State<VisualizerScenesSetting> createState() =>
      _VisualizerScenesSettingState();
}

class _VisualizerScenesSettingState extends State<VisualizerScenesSetting> {
  bool _isExpanded = false;

  @override
  Widget build(BuildContext context) {
    final provider = context.watch<VisualizerScenesProvider>();
    if (!isVisualizerSupported || provider.gpu != true) {
      return const SizedBox.shrink();
    }

    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final scenes = provider.arrangedScenes;
    final enabledCount = scenes.where((scene) => scene.enabled).length;

    return Padding(
      padding: const EdgeInsets.all(4),
      child: Expander(
        onStateChanged: (open) {
          if (!mounted) return;
          setState(() => _isExpanded = open);
        },
        header: Padding(
          padding: const EdgeInsets.symmetric(vertical: 11),
          child: SettingsBlockTitle(
            title: s.visualizerScenes,
            subtitle: s.visualizerScenesSubtitle,
          ),
        ),
        content: _isExpanded
            ? SizedBox(
                width: double.maxFinite,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    PointerAdaptiveReorderableList(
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
                                      content: Text.rich(
                                        TextSpan(
                                          children: [
                                            TextSpan(
                                              text: scene.isCoverWall
                                                  ? s.coverWall
                                                  : scene.name,
                                            ),
                                          ],
                                        ),
                                      ),
                                      checked: scene.enabled,
                                      onChanged:
                                          scene.enabled && enabledCount <= 1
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
                                  color: theme.resources.textFillColorSecondary,
                                ),
                              ],
                            ),
                          ),
                      ],
                    ),
                  ],
                ),
              )
            : const SizedBox.shrink(),
      ),
    );
  }
}
