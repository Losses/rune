import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/platform.dart';
import '../../../widgets/settings/settings_box_combo_box.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';

/// The characters the agent can draw, each backed by a catalog in
/// `visualizer/characters/`. Add a name here when its catalog lands.
const kAgentCharacters = <String>[kAgentDefaultSkin];

/// The picker for the agent's character. The agent reads the stored skin when
/// it opens.
class AssistantCharacterSetting extends StatefulWidget {
  const AssistantCharacterSetting({super.key});

  @override
  AssistantCharacterSettingState createState() =>
      AssistantCharacterSettingState();
}

class AssistantCharacterSettingState extends State<AssistantCharacterSetting> {
  String character = kAgentDefaultSkin;

  @override
  void initState() {
    super.initState();
    if (isDesktop) _loadCharacter();
  }

  Future<void> _loadCharacter() async {
    final stored = await $settingsManager.getValue<String>(kAgentSkinKey);
    if (!mounted) return;
    setState(() {
      // A skin stored by an older build may no longer have a catalog.
      character = kAgentCharacters.contains(stored)
          ? stored!
          : kAgentDefaultSkin;
    });
  }

  Future<void> _updateCharacter(String value) async {
    setState(() {
      character = value;
    });
    await $settingsManager.setValue(kAgentSkinKey, value);
  }

  @override
  Widget build(BuildContext context) {
    // The agent only lives on desktops.
    if (!isDesktop) return const SizedBox.shrink();

    final s = S.of(context);
    return SettingsBoxComboBox<String>(
      title: s.assistantCharacter,
      subtitle: s.assistantCharacterSubtitle,
      value: character,
      items: [
        for (final name in kAgentCharacters)
          SettingsBoxComboBoxItem(value: name, title: name),
      ],
      onChanged: (newValue) {
        if (newValue != null) {
          _updateCharacter(newValue);
        }
      },
    );
  }
}