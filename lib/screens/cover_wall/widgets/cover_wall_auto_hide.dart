import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/platform.dart';
import '../../../providers/router_path.dart';
import '../../../providers/visualizer_lab.dart';
import '../../../providers/visualizer_scenes.dart';
import '../../../widgets/directional_input/directional_auto_hide.dart';

/// Hides the controls of the shell over the visualizer of the cover wall page
/// on a device driven by a remote, where the visualizer fills the screen. The
/// plain cover wall keeps its controls, and so does the visualizer lab, which
/// is made of them. On other devices it is [child] itself.
class CoverWallAutoHide extends StatelessWidget {
  const CoverWallAutoHide({
    super.key,
    required this.child,
    this.idleDelay = directionalAutoHideDelay,
  });

  /// The shell.
  final Widget child;

  /// How long the controls stay without a key press.
  final Duration idleDelay;

  @override
  Widget build(BuildContext context) {
    if (!usesDirectionalInput) return child;
    final onPage = context.select<RouterPathProvider, bool>(
      (p) => p.path == '/cover_wall',
    );
    final visualizer = context.select<VisualizerScenesProvider, bool>(
      (p) => p.showVisualizer,
    );
    final lab = watchVisualizerLabMode(context);
    return DirectionalAutoHideScope(
      active: onPage && visualizer && !lab,
      idleDelay: idleDelay,
      child: child,
    );
  }
}
