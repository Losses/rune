import 'package:fluent_ui/fluent_ui.dart';

import '../../../../constants/configurations.dart';
import '../../../../utils/settings_manager.dart';
import '../../../../widgets/banding_animation/branding_animation.dart';
import '../../../../widgets/settings/settings_box_combo_box.dart';

import '../../constants/branding_sfx.dart';

class BrandingAnimationSettings extends StatefulWidget {
  const BrandingAnimationSettings({super.key});

  @override
  BrandingAnimationSettingsState createState() =>
      BrandingAnimationSettingsState();
}

class BrandingAnimationSettingsState extends State<BrandingAnimationSettings> {
  String brandingSfx = defaultStartUpSfx;
  final SettingsManager _settingsManager = SettingsManager();

  @override
  void initState() {
    super.initState();
    _loadSettings();
  }

  Future<void> _loadSettings() async {
    final storedSfx = await _settingsManager.getValue<String>(kBandingSfxKey);
    if (!mounted) return;
    if (storedSfx != null) {
      setState(() => brandingSfx = storedSfx);
    }
  }

  @override
  Widget build(BuildContext context) {
    final items = bandingSfxConfig(context)
        .map(
          (e) => SettingsBoxComboBoxItem<String>(
            value: e.value,
            title: e.title,
          ),
        )
        .toList();

    return SettingsBoxComboBox<String>(
      title: 'Branding Animation SFX',
      subtitle:
          'Customize the sound effects for your branding animation. Choose from two unique styles designed by our collaborator, musician Sh4-RA.',
      value: brandingSfx,
      items: items,
      onChanged: (value) {
        if (value == null) return;
        setState(() => brandingSfx = value);
        _settingsManager.setValue<String>(kBandingSfxKey, value);
      },
    );
  }
}
