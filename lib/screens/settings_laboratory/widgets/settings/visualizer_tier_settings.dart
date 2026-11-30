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

  /// A tier's name with the budget its [TierProfile] sets, so the label
  /// follows the profile: `Tier 0 · Ultra Light (0.35x ≤480p, 20 fps)`.
  static String _tierLabel(VisualizerTier tier, String name) {
    final profile = TierProfile.forTier(tier);
    return 'Tier ${tier.number} · $name '
        '(${profile.renderScale.toStringAsFixed(2)}x '
        '≤${profile.maxHeight}p, ${profile.targetFps} fps)';
  }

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
      for (final (tier, icon, name) in [
        (VisualizerTier.t0, Symbols.speed, 'Ultra Light'),
        (VisualizerTier.t1, Symbols.memory, 'Low'),
        (VisualizerTier.t2, Symbols.tune, 'Medium'),
        (VisualizerTier.t3, Symbols.high_quality, 'High'),
      ])
        SettingsComboBoxItem<String>(
          value: tier.storageValue,
          icon: icon,
          text: _tierLabel(tier, name),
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
