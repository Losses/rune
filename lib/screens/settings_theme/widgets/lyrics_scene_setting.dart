import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../providers/visualizer_scenes.dart';
import '../../../utils/l10n.dart';
import '../../../utils/visualizer_supported.dart';
import '../../../widgets/settings/settings_box_toggle.dart';

/// Whether the scene of the cover wall shows behind the lyrics too. Left out
/// where the scenes are: without a GPU for them, or until that is known.
class LyricsSceneSetting extends StatelessWidget {
  const LyricsSceneSetting({super.key});

  @override
  Widget build(BuildContext context) {
    final (gpu, behindLyrics) = context
        .select<VisualizerScenesProvider, (bool?, bool)>(
          (p) => (p.gpu, p.behindLyrics),
        );
    if (!isVisualizerSupported || gpu != true) {
      return const SizedBox.shrink();
    }

    final s = S.of(context);
    return SettingsBoxToggle(
      title: s.lyricsScene,
      subtitle: s.lyricsSceneSubtitle,
      value: behindLyrics,
      onChanged: context.read<VisualizerScenesProvider>().setBehindLyrics,
    );
  }
}
