import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../../providers/visualizer_lab.dart';
import '../../../../providers/visualizer_scenes.dart';
import '../../../../utils/platform.dart';
import '../../../../utils/visualizer_supported.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

import '../../constants/visualizer_lab.dart';

class VisualizerLabSettings extends StatelessWidget {
  const VisualizerLabSettings({super.key});

  @override
  Widget build(BuildContext context) {
    // Without a GPU for the scenes there is no visualizer to look into.
    final gpu = context.select<VisualizerScenesProvider, bool?>((p) => p.gpu);
    // The lab is worked with a pointer, which a remote does not have.
    if (!isVisualizerSupported || usesDirectionalInput || gpu != true) {
      return const SizedBox.shrink();
    }

    final provider = context.watch<VisualizerLabProvider>();

    final items = visualizerLabConfig(context)
        .map(
          (e) => SettingsBoxComboBoxItem<String>(
            value: e.value,
            title: e.title,
          ),
        )
        .toList();

    return SettingsBoxComboBox<String>(
      title: 'Visualizer Lab',
      subtitle:
          "Add an item to the playback controller's menu that opens the lab over the visualizer page.",
      value: provider.enabled ? 'true' : 'false',
      items: items,
      onChanged: (value) {
        if (value == null) return;
        provider.setEnabled(value == 'true');
      },
    );
  }
}
