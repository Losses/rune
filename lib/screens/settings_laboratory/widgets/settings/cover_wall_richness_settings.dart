import 'package:fluent_ui/fluent_ui.dart';

import '../../../../constants/configurations.dart';
import '../../../../utils/settings_manager.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

import '../../constants/cover_wall_item_count.dart';

class CoverWallRichnessSettings extends StatefulWidget {
  const CoverWallRichnessSettings({super.key});

  @override
  CoverWallRichnessSettingsState createState() =>
      CoverWallRichnessSettingsState();
}

class CoverWallRichnessSettingsState extends State<CoverWallRichnessSettings> {
  String randomCoverWallCount = '40';
  final SettingsManager _settingsManager = SettingsManager();

  @override
  void initState() {
    super.initState();
    _loadSettings();
  }

  Future<void> _loadSettings() async {
    final storedCount = await _settingsManager.getValue<String>(
      kRandomCoverWallCountKey,
    );
    if (!mounted) return;
    if (storedCount != null) {
      setState(() => randomCoverWallCount = storedCount);
    }
  }

  @override
  Widget build(BuildContext context) {
    final items = randomCoverWallCountConfig(context)
        .map(
          (e) => SettingsBoxComboBoxItem<String>(
            value: e.value,
            title: e.title,
          ),
        )
        .toList();

    return SettingsBoxComboBox<String>(
      title: 'Cover Wall Richness',
      subtitle:
          'Customize the maximum number of covers displayed on the cover wall. Please note that having too many may lead to insufficient operating system memory.',
      value: randomCoverWallCount,
      items: items,
      onChanged: (value) {
        if (value == null) return;
        setState(() => randomCoverWallCount = value);
        _settingsManager.setValue<String>(kRandomCoverWallCountKey, value);
      },
    );
  }
}
