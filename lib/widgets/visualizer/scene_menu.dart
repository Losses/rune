import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../providers/visualizer_scenes.dart';
import '../../utils/l10n.dart';
import '../../utils/router/router_aware_flyout_controller.dart';
import '../context_menu_wrapper.dart';
import '../playback_controller/static_menu_flyout.dart';

/// Opens a menu of the visualizer's scenes on a right click anywhere on
/// [child], or a long press on a touch screen. What is on [child] handles its
/// own clicks first.
class SceneMenu extends StatefulWidget {
  const SceneMenu({
    super.key,
    this.enabled = true,
    this.alwaysOffersCovers = false,
    required this.current,
    required this.onChosen,
    this.theme,
    required this.child,
  });

  /// Whether there is a menu; there is none either without the visualizer.
  final bool enabled;

  /// Whether the menu has the cover wall also when the user unchecked it.
  final bool alwaysOffersCovers;

  /// The path of the scene on screen, which is checked.
  final String? Function() current;

  /// Takes the path of the scene the user chose.
  final ValueChanged<String> onChosen;

  /// The theme of the menu, where it is not that around this widget.
  final FluentThemeData Function()? theme;

  final Widget child;

  @override
  State<SceneMenu> createState() => _SceneMenuState();
}

class _SceneMenuState extends State<SceneMenu> {
  final _controller = RouterAwareFlyoutController();
  final _attachKey = GlobalKey();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  Future<void> _open(Offset localPosition) async {
    final targetContext = _attachKey.currentContext;
    if (!mounted || !widget.enabled || targetContext == null) return;
    final provider = context.read<VisualizerScenesProvider>();
    if (!provider.showVisualizer) return;
    // The menu goes on the app's own navigator: the page's is under the
    // playback controller and the navigation bar, which would cover it.
    final navigator = Navigator.of(context, rootNavigator: true);
    final box = targetContext.findRenderObject() as RenderBox;
    final position = box.localToGlobal(
      localPosition,
      ancestor: navigator.context.findRenderObject(),
    );
    // The flyout is outside the page, so it needs the page's theme (dark over
    // a scene in light mode).
    final theme = widget.theme?.call() ?? FluentTheme.of(context);
    final s = S.of(context);
    final current = widget.current();

    await _controller.showFlyout(
      position: position,
      navigatorKey: navigator,
      builder: (_) => FluentTheme(
        data: theme,
        child: StaticMenuFlyout(
          items: [
            for (final scene in provider.scenes)
              if (scene.enabled ||
                  widget.alwaysOffersCovers && scene.isCoverWall)
                MenuFlyoutItem(
                  leading: scene.path == current
                      ? const Icon(Symbols.check)
                      : null,
                  text: Text(scene.isCoverWall ? s.coverWall : scene.name),
                  onPressed: () => widget.onChosen(scene.path),
                ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => ContextMenuWrapper(
    onContextMenu: _open,
    onMiddleClick: (_) {},
    contextAttachKey: _attachKey,
    contextController: _controller,
    child: widget.child,
  );
}
