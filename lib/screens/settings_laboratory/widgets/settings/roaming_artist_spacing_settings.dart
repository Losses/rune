import 'package:fluent_ui/fluent_ui.dart';

import '../../../../constants/configurations.dart';
import '../../../../constants/settings_manager.dart';
import '../../../../utils/api/set_roaming_config.dart';
import '../../../../utils/l10n.dart';
import '../../utils/settings_combo_box_item.dart';
import '../settings_card.dart';
import '../settings_combo_box.dart';

class RoamingArtistSpacingSettings extends StatefulWidget {
  const RoamingArtistSpacingSettings({super.key});

  @override
  RoamingArtistSpacingSettingsState createState() =>
      RoamingArtistSpacingSettingsState();
}

class RoamingArtistSpacingSettingsState
    extends State<RoamingArtistSpacingSettings> {
  static const List<int> _supportedSpacings = [0, 2, 3, 5, 8];

  int artistSpacing = kDefaultRoamingArtistSpacing;

  @override
  void initState() {
    super.initState();
    _loadSettings();
  }

  Future<void> _loadSettings() async {
    final storedSpacing = await $settingsManager.getValue<int>(
      kRoamingArtistSpacingKey,
    );
    if (!mounted) return;
    if (storedSpacing != null && _supportedSpacings.contains(storedSpacing)) {
      setState(() => artistSpacing = storedSpacing);
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final items = [
      SettingsComboBoxItem(value: 0, text: s.roamingArtistSpacingOff),
      SettingsComboBoxItem(value: 2, text: s.roamingArtistSpacingTracks(2)),
      SettingsComboBoxItem(
        value: 3,
        text: s.roamingArtistSpacingTracksDefault(3),
      ),
      SettingsComboBoxItem(value: 5, text: s.roamingArtistSpacingTracks(5)),
      SettingsComboBoxItem(value: 8, text: s.roamingArtistSpacingTracks(8)),
    ];

    return SettingsCard(
      title: s.roamingArtistSpacing,
      description: s.roamingArtistSpacingSubtitle,
      content: SettingsComboBox<int>(
        value: artistSpacing,
        items: items,
        onChanged: (value) async {
          if (value == null) return;
          setState(() => artistSpacing = value);
          await $settingsManager.setValue<int>(kRoamingArtistSpacingKey, value);
          await setRoamingConfig();
        },
      ),
    );
  }
}
