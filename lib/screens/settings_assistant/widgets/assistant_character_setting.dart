import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/platform.dart';
import '../../../widgets/assistant/assistant_cast.dart';
import '../../../widgets/settings/settings_box_combo_box.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';

/// The picker for the assistant's character. An open assistant changes places with
/// the new one.
class AssistantCharacterSetting extends StatefulWidget {
  const AssistantCharacterSetting({super.key});

  @override
  AssistantCharacterSettingState createState() =>
      AssistantCharacterSettingState();
}

class AssistantCharacterSettingState extends State<AssistantCharacterSetting> {
  String character = kAssistantDefaultSkin;

  @override
  void initState() {
    super.initState();
    if (isDesktop) _loadCharacter();
  }

  Future<void> _loadCharacter() async {
    final stored = await $settingsManager.getValue<String>(kAssistantSkinKey);
    if (!mounted) return;
    setState(() {
      character = assistantCharacterNamed(stored).name;
    });
  }

  Future<void> _updateCharacter(String value) async {
    setState(() {
      character = value;
    });
    await $settingsManager.setValue(kAssistantSkinKey, value);
  }

  @override
  Widget build(BuildContext context) {
    // The assistant only lives on desktops.
    if (!isDesktop) return const SizedBox.shrink();

    final s = S.of(context);
    return SettingsBoxComboBox<String>(
      title: s.assistantCharacter,
      subtitle: s.assistantCharacterSubtitle,
      value: character,
      items: [
        for (final entry in kAssistantCharacters)
          SettingsBoxComboBoxItem(value: entry.name, title: entry.name),
      ],
      onChanged: (newValue) {
        if (newValue != null) {
          _updateCharacter(newValue);
        }
      },
    );
  }
}