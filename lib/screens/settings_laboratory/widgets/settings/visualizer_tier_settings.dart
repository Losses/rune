import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../../providers/visualizer_tier.dart';
import '../../utils/settings_combo_box_item.dart';
import '../settings_card.dart';
import '../settings_combo_box.dart';

/// Persisted visualizer shader quality tier setting (`Auto` or `T0..T3`).
class VisualizerTierSettings extends StatelessWidget {
  const VisualizerTierSettings({super.key});

  static const String _autoValue = 'auto';

  @override
  Widget build(BuildContext context) {
    final tierProvider = context.watch<VisualizerTierProvider>();
    final autoLabel = tierProvider.autoTier.shortLabel;
    final gpuName = tierProvider.gpuName;

    final items = <SettingsComboBoxItem<String>>[
      SettingsComboBoxItem<String>(
        value: _autoValue,
        icon: Symbols.auto_awesome,
        text: 'Auto ($autoLabel)',
      ),
      const SettingsComboBoxItem<String>(
        value: 't0',
        icon: Symbols.speed,
        text: 'Tier 0 · Ultra Light (0.45x ≤540p, 24 fps)',
      ),
      const SettingsComboBoxItem<String>(
        value: 't1',
        icon: Symbols.memory,
        text: 'Tier 1 · Low (0.65x ≤720p, 30 fps)',
      ),
      const SettingsComboBoxItem<String>(
        value: 't2',
        icon: Symbols.tune,
        text: 'Tier 2 · Medium (0.85x ≤900p, 60 fps)',
      ),
      const SettingsComboBoxItem<String>(
        value: 't3',
        icon: Symbols.high_quality,
        text: 'Tier 3 · High (1.00x ≤1080p, 60 fps)',
      ),
    ];

    final current = tierProvider.overrideTier?.storageValue ?? _autoValue;
    final gpuDetail = gpuName != null && gpuName.isNotEmpty
        ? ' Detected GPU: $gpuName ($autoLabel).'
        : '';

    return SettingsCard(
      title: 'Visualizer Performance Tier',
      description:
          'Controls shader render resolution, raymarching budget, and post-processing passes.$gpuDetail',
      content: SettingsComboBox<String>(
        value: current,
        items: items,
        onChanged: (value) {
          if (value == null) return;
          tierProvider.setOverride(VisualizerTier.fromStorage(value));
        },
      ),
    );
  }
}
