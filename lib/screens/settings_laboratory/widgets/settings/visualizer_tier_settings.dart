import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../../providers/visualizer_tier.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

import '../../constants/visualizer_tier.dart';

/// Persisted visualizer tier setting: Automatic or one of the four tiers.
class VisualizerTierSettings extends StatelessWidget {
  const VisualizerTierSettings({super.key});

  @override
  Widget build(BuildContext context) {
    final tierProvider = context.watch<VisualizerTierProvider>();
    final config = visualizerTierConfig(context);
    final automatic = config
        .firstWhere((e) => e.value == tierProvider.autoTier.storageValue)
        .title;
    final gpuName = tierProvider.gpuName;
    final detected = gpuName != null && gpuName.isNotEmpty
        ? ' Automatic mode uses $automatic for $gpuName.'
        : ' Automatic mode uses $automatic.';

    return SettingsBoxComboBox<String>(
      title: 'Visualizer Performance Tier',
      subtitle:
          "Set the visualizer's performance tier. Lower tiers draw at a lower resolution and frame rate, with fewer effects.$detected",
      value:
          tierProvider.overrideTier?.storageValue ?? kVisualizerTierAutomatic,
      items: config
          .map(
            (e) => SettingsBoxComboBoxItem<String>(
              value: e.value,
              title: e.title,
            ),
          )
          .toList(),
      onChanged: (value) {
        if (value == null) return;
        tierProvider.setOverride(VisualizerTier.fromStorage(value));
      },
    );
  }
}
