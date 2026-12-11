import 'package:fluent_ui/fluent_ui.dart';

import '../../../../constants/configurations.dart';
import '../../../../utils/settings_manager.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

import '../../constants/cafe_mode.dart';

class CafeModeSettings extends StatefulWidget {
  const CafeModeSettings({super.key});

  @override
  CafeModeSettingsState createState() => CafeModeSettingsState();
}

class CafeModeSettingsState extends State<CafeModeSettings> {
  String cafeMode = 'false';
  final SettingsManager _settingsManager = SettingsManager();

  @override
  void initState() {
    super.initState();
    _loadSettings();
  }

  Future<void> _loadSettings() async {
    final storedCafeMode = await _settingsManager.getValue<String>(
      kCafeModeKey,
    );
    if (!mounted) return;
    if (storedCafeMode != null) {
      setState(() => cafeMode = storedCafeMode);
    }
  }

  @override
  Widget build(BuildContext context) {
    final items = cafeModeConfig(context)
        .map(
          (e) => SettingsBoxComboBoxItem<String>(
            value: e.value,
            title: e.title,
          ),
        )
        .toList();

    return SettingsBoxComboBox<String>(
      title: 'Café Mode',
      subtitle:
          'Automatically launch into the Cover Art Wall interface. A random track will then be selected in Roaming mode.',
      value: cafeMode,
      items: items,
      onChanged: (value) {
        if (value == null) return;
        setState(() => cafeMode = value);
        _settingsManager.setValue<String>(kCafeModeKey, value);
      },
    );
  }
}
