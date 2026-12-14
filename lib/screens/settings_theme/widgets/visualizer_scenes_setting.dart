import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../providers/visualizer_scenes.dart';
import '../../../utils/dialogs/settings/show_visualizer_scenes_dialog.dart';
import '../../../utils/l10n.dart';
import '../../../utils/visualizer_supported.dart';
import '../../../widgets/settings/settings_action_block.dart';

/// Opens the modal dialog for enabling and reordering visualizer scenes.
/// Without a GPU for the scenes (or until it is known) the section is left out,
/// as the visualizer is.
class VisualizerScenesSetting extends StatelessWidget {
  const VisualizerScenesSetting({super.key});

  @override
  Widget build(BuildContext context) {
    final gpu = context.select<VisualizerScenesProvider, bool?>((p) => p.gpu);
    if (!isVisualizerSupported || gpu != true) {
      return const SizedBox.shrink();
    }

    final s = S.of(context);
    return SettingsActionBlock(
      title: s.visualizerScenes,
      subtitle: s.visualizerScenesSubtitle,
      buttonLabel: s.customize,
      onPressed: () => showVisualizerScenesDialog(context),
    );
  }
}
