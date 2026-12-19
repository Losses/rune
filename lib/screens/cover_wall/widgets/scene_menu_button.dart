import 'package:flutter/foundation.dart';
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../utils/l10n.dart';
import '../../../utils/router/router_aware_flyout_controller.dart';
import '../../../widgets/rune_clickable.dart';
import '../../../providers/visualizer_scenes.dart';

/// The items of the menu that chooses a scene: the checked ones among
/// [scenes], with the one at [current] marked. [coverWall] names the cover
/// wall, which is a scene among the others.
List<MenuFlyoutItemBase> sceneMenuItems({
  required List<VisualizerScene> scenes,
  required String? current,
  required String coverWall,
  required ValueChanged<String> onSelected,
}) => [
  for (final scene in scenes)
    if (scene.enabled)
      MenuFlyoutItem(
        leading: scene.path == current ? const Icon(Symbols.check) : null,
        text: Text(scene.isCoverWall ? coverWall : scene.name),
        onPressed: () => onSelected(scene.path),
      ),
];

/// A button that opens the list of scenes as a menu. A remote has no right
/// button to open the page's context menu with, so the list is a control of
/// its own there.
class SceneMenuButton extends StatefulWidget {
  const SceneMenuButton({
    super.key,
    required this.current,
    required this.onSelected,
  });

  /// The path of the scene on screen, which the menu marks.
  final ValueListenable<String?> current;

  /// Called with the path of the scene that was chosen.
  final ValueChanged<String> onSelected;

  @override
  State<SceneMenuButton> createState() => _SceneMenuButtonState();
}

class _SceneMenuButtonState extends State<SceneMenuButton> {
  final _menu = RouterAwareFlyoutController();

  @override
  void dispose() {
    _menu.dispose();
    super.dispose();
  }

  void _open() {
    final provider = context.read<VisualizerScenesProvider>();
    final s = S.of(context);
    // The menu is shown outside the page, so it needs the page's theme (dark
    // over a scene in light mode).
    final theme = FluentTheme.of(context);
    _menu.showFlyout(
      // The page's own navigator is under the playback controller and the
      // navigation bar, which would cover the menu.
      navigatorKey: Navigator.of(context, rootNavigator: true),
      builder: (_) => FluentTheme(
        data: theme,
        child: MenuFlyout(
          items: sceneMenuItems(
            scenes: provider.scenes,
            current: widget.current.value,
            coverWall: s.coverWall,
            onSelected: widget.onSelected,
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return Tooltip(
      message: S.of(context).visualizerScenes,
      child: FlyoutTarget(
        controller: _menu.controller,
        child: RuneClickable(
          onPressed: _open,
          child: const Icon(Symbols.animation, size: 24),
        ),
      ),
    );
  }
}
