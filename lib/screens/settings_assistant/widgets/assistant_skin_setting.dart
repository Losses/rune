import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/platform.dart';
import '../../../widgets/assistant/assistant_bellamy.dart';
import '../../../widgets/settings/settings_box_combo_box.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';

/// The picker for the sheep's outfit. It writes the same setting the assistant's
/// options bubble writes, so an open assistant changes its clothes live.
class AssistantSkinSetting extends StatefulWidget {
  const AssistantSkinSetting({super.key});

  @override
  AssistantSkinSettingState createState() => AssistantSkinSettingState();
}

class AssistantSkinSettingState extends State<AssistantSkinSetting> {
  String skin = kBellamyClassicSkin.name;
  StreamSubscription? _setting;

  @override
  void initState() {
    super.initState();
    if (!isDesktop) return;
    _loadSkin();
    _setting = $settingsManager.listenValue<String>(
      kAssistantSheepSkinKey,
      (value) {
        if (!mounted) return;
        setState(() => skin = bellamySkinNamed(value).name);
      },
    );
  }

  Future<void> _loadSkin() async {
    final stored = await $settingsManager.getValue<String>(kAssistantSheepSkinKey);
    if (!mounted) return;
    setState(() => skin = bellamySkinNamed(stored).name);
  }

  Future<void> _updateSkin(String value) async {
    setState(() => skin = value);
    await $settingsManager.setValue(kAssistantSheepSkinKey, value);
  }

  @override
  void dispose() {
    _setting?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    // The assistant only lives on desktops.
    if (!isDesktop) return const SizedBox.shrink();

    final s = S.of(context);
    return SettingsBoxComboBox<String>(
      title: s.assistantSkin,
      subtitle: s.assistantSkinSubtitle,
      value: skin,
      items: [
        for (final entry in kBellamySkins)
          SettingsBoxComboBoxItem(value: entry.name, title: entry.name),
      ],
      onChanged: (newValue) {
        if (newValue != null) {
          _updateSkin(newValue);
        }
      },
    );
  }
}