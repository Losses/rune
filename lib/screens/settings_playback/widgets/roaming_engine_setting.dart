import 'package:fluent_ui/fluent_ui.dart';

import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';
import '../../../utils/api/set_roaming_config.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_box_combo_box.dart';

class RoamingEngineSetting extends StatefulWidget {
  const RoamingEngineSetting({super.key});

  @override
  RoamingEngineSettingState createState() => RoamingEngineSettingState();
}

class RoamingEngineSettingState extends State<RoamingEngineSetting> {
  String roamingEngine = kDefaultRoamingEngine;

  @override
  void initState() {
    super.initState();
    _loadRoamingEngine();
  }

  Future<void> _loadRoamingEngine() async {
    final storedEngine = await $settingsManager.getValue<String>(
      kRoamingEngineKey,
    );
    if (!mounted) return;
    setState(() {
      roamingEngine = storedEngine ?? kDefaultRoamingEngine;
    });
  }

  Future<void> _updateRoamingEngine(String newEngine) async {
    setState(() {
      roamingEngine = newEngine;
    });
    await $settingsManager.setValue(kRoamingEngineKey, newEngine);
    await setRoamingConfig();
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);

    return SettingsBoxComboBox(
      title: s.roamingEngine,
      subtitle: s.roamingEngineSubtitle,
      value: roamingEngine,
      items: [
        SettingsBoxComboBoxItem(value: 'auto', title: s.roamingEngineAuto),
        SettingsBoxComboBoxItem(
          value: 'semantic',
          title: s.roamingEngineSemantic,
        ),
        SettingsBoxComboBoxItem(
          value: 'acoustic',
          title: s.roamingEngineAcoustic,
        ),
      ],
      onChanged: (newValue) {
        if (newValue != null) {
          _updateRoamingEngine(newValue);
        }
      },
    );
  }
}
