import 'package:fluent_ui/fluent_ui.dart';

import '../../../../constants/configurations.dart';
import '../../../../utils/settings_manager.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

import '../../constants/mild_spectrum.dart';

class MildSpectrumSettings extends StatefulWidget {
  const MildSpectrumSettings({super.key});

  @override
  MildSpectrumSettingsState createState() => MildSpectrumSettingsState();
}

class MildSpectrumSettingsState extends State<MildSpectrumSettings> {
  String mildSpectrum = 'false';
  final SettingsManager _settingsManager = SettingsManager();

  @override
  void initState() {
    super.initState();
    _loadSettings();
  }

  Future<void> _loadSettings() async {
    final storedMildSpectrum = await _settingsManager.getValue<String>(
      kMildSpectrumKey,
    );
    if (!mounted) return;
    if (storedMildSpectrum != null) {
      setState(() => mildSpectrum = storedMildSpectrum);
    }
  }

  @override
  Widget build(BuildContext context) {
    final items = mildSpectrumConfig(context)
        .map(
          (e) => SettingsBoxComboBoxItem<String>(
            value: e.value,
            title: e.title,
          ),
        )
        .toList();

    return SettingsBoxComboBox<String>(
      title: 'Mild Spectrum',
      subtitle:
          'Enjoy a softer visual experience with reduced motion and gentle animations. Ideal for a nostalgic feel.',
      value: mildSpectrum == 'true' ? 'true' : 'false',
      items: items,
      onChanged: (value) {
        if (value == null) return;
        setState(() => mildSpectrum = value);
        _settingsManager.setValue<String>(kMildSpectrumKey, value);
      },
    );
  }
}
