import 'package:fluent_ui/fluent_ui.dart';

import '../../../../constants/configurations.dart';
import '../../../../constants/settings_manager.dart';
import '../../../../utils/api/set_roaming_config.dart';
import '../../../../utils/l10n.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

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
      SettingsBoxComboBoxItem<int>(value: 0, title: s.roamingArtistSpacingOff),
      SettingsBoxComboBoxItem<int>(
        value: 2,
        title: s.roamingArtistSpacingTracks(2),
      ),
      SettingsBoxComboBoxItem<int>(
        value: 3,
        title: s.roamingArtistSpacingTracksDefault(3),
      ),
      SettingsBoxComboBoxItem<int>(
        value: 5,
        title: s.roamingArtistSpacingTracks(5),
      ),
      SettingsBoxComboBoxItem<int>(
        value: 8,
        title: s.roamingArtistSpacingTracks(8),
      ),
    ];

    return SettingsBoxComboBox<int>(
      title: s.roamingArtistSpacing,
      subtitle: s.roamingArtistSpacingSubtitle,
      value: artistSpacing,
      items: items,
      onChanged: (value) async {
        if (value == null) return;
        setState(() => artistSpacing = value);
        await $settingsManager.setValue<int>(kRoamingArtistSpacingKey, value);
        await setRoamingConfig();
      },
    );
  }
}
