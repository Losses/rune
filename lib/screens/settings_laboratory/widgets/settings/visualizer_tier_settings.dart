import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../../providers/visualizer_tier.dart';
import '../../constants/visualizer_tier.dart';
import '../../utils/settings_combo_box_item.dart';
import '../settings_card.dart';
import '../settings_combo_box.dart';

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

    return SettingsCard(
      title: 'Visualizer Performance Tier',
      description:
          'Set the visualizer\'s performance tier. Lower tiers draw at a lower resolution and frame rate, with fewer effects.$detected',
      content: SettingsComboBox<String>(
        value:
            tierProvider.overrideTier?.storageValue ?? kVisualizerTierAutomatic,
        items: config
            .map(
              (e) => SettingsComboBoxItem(
                value: e.value,
                icon: e.icon,
                text: e.title,
              ),
            )
            .toList(),
        onChanged: (value) {
          if (value == null) return;
          tierProvider.setOverride(VisualizerTier.fromStorage(value));
        },
      ),
    );
  }
}
