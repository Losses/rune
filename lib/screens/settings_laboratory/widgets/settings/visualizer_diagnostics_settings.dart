import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../../providers/visualizer_scenes.dart';
import '../../../../utils/visualizer_supported.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

import '../../constants/visualizer_diagnostics.dart';

class VisualizerDiagnosticsSettings extends StatelessWidget {
  const VisualizerDiagnosticsSettings({super.key});

  @override
  Widget build(BuildContext context) {
    if (!isVisualizerSupported) return const SizedBox.shrink();

    final provider = context.watch<VisualizerScenesProvider>();

    final items = visualizerDiagnosticsConfig(context)
        .map(
          (e) => SettingsBoxComboBoxItem<String>(
            value: e.value,
            title: e.title,
          ),
        )
        .toList();

    return SettingsBoxComboBox<String>(
      title: 'Visualizer Diagnostics',
      subtitle:
          'Also write which GPU the visualizer runs on and how its frames reach the screen to the Log page. Its errors are always there.',
      value: provider.log ? 'true' : 'false',
      items: items,
      onChanged: (value) {
        if (value == null) return;
        provider.setLog(value == 'true');
      },
    );
  }
}
