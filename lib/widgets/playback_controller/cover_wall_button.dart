import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../providers/router_path.dart';
import '../../providers/visualizer_scenes.dart';
import '../../utils/router/history.dart';
import '../../utils/router/navigation.dart';
import '../../utils/navigation/utils/escape_from_cover_art_wall.dart';

import '../rune_clickable.dart';

void showCoverArtWall() {
  if (!$hasLibraryNavigator || $history.hasModal) return;
  final path = $router.path;
  if (path == '/cover_wall') {
    escapeFromCoverArtWall();
  } else {
    if (path == '/lyrics') {
      $replace('/cover_wall');
    } else {
      $push('/cover_wall');
    }
  }
}

class CoverWallButton extends StatelessWidget {
  final List<Shadow>? shadows;

  const CoverWallButton({
    super.key,
    required this.shadows,
  });

  @override
  Widget build(BuildContext context) {
    final visualizer = context.select<VisualizerScenesProvider, bool>(
      (p) => p.showVisualizer,
    );

    return RuneClickable(
      onPressed: () => showCoverArtWall(),
      child: Icon(
        visualizer ? Symbols.graphic_eq : Symbols.photo_frame,
        shadows: shadows,
      ),
    );
  }
}
