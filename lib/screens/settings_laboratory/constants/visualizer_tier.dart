import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/material_symbols_icons.dart';

import '../../../providers/visualizer_tier.dart';
import '../../../utils/dialogs/mix/widgets/select_input_section.dart';

/// The value of the choice that leaves the tier to the detected GPU.
const kVisualizerTierAutomatic = 'auto';

List<SelectItem> visualizerTierConfig(BuildContext context) => [
  SelectItem(
    value: kVisualizerTierAutomatic,
    title: 'Automatic',
    icon: Symbols.auto_awesome,
  ),
  SelectItem(
    value: VisualizerTier.t0.storageValue,
    title: 'Ultra Light',
    icon: Symbols.speed,
  ),
  SelectItem(
    value: VisualizerTier.t1.storageValue,
    title: 'Low',
    icon: Symbols.memory,
  ),
  SelectItem(
    value: VisualizerTier.t2.storageValue,
    title: 'Medium',
    icon: Symbols.tune,
  ),
  SelectItem(
    value: VisualizerTier.t3.storageValue,
    title: 'High',
    icon: Symbols.high_quality,
  ),
];
