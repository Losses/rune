import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../../constants/configurations.dart';
import '../../../../providers/responsive_providers.dart';
import '../../../../utils/settings_manager.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

import '../../constants/force_zune.dart';

class ForceZuneSettings extends StatefulWidget {
  const ForceZuneSettings({super.key});

  @override
  ForceZuneSettingsState createState() => ForceZuneSettingsState();
}

class ForceZuneSettingsState extends State<ForceZuneSettings> {
  bool zuneMode = false;
  final SettingsManager _settingsManager = SettingsManager();

  @override
  void initState() {
    super.initState();
    _loadSettings();
  }

  Future<void> _loadSettings() async {
    final storedZuneMode = await _settingsManager.getValue<String>(
      kForceLayoutModeKey,
    );
    if (!mounted) return;
    if (storedZuneMode != null) {
      setState(() => zuneMode = storedZuneMode == 'zune');
    }
  }

  @override
  Widget build(BuildContext context) {
    final r = Provider.of<ResponsiveProvider>(context, listen: false);

    final items = forceZuneConfig(context)
        .map(
          (e) => SettingsBoxComboBoxItem<String>(
            value: e.value,
            title: e.title,
          ),
        )
        .toList();

    return SettingsBoxComboBox<String>(
      title: 'Force Zune Mode',
      subtitle:
          'Force the responsive grid to resolved as Zune mode, offering you a mobile experience.',
      value: zuneMode ? 'true' : 'false',
      items: items,
      onChanged: (value) {
        if (value == null) return;
        setState(() => zuneMode = value == 'true');
        if (value == 'true') {
          _settingsManager.setValue<String>(kForceLayoutModeKey, 'zune');
        } else {
          _settingsManager.removeValue(kForceLayoutModeKey);
        }

        r.updateForceLayoutConfig();
      },
    );
  }
}
