import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/platform.dart';
import '../../../widgets/assistant/assistant_cast.dart';
import '../../../widgets/settings/settings_box_combo_box.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';

/// The picker for the look of the chosen character: the sheep's outfit or the color
/// of the hand's glove. It writes the same setting the assistant's options bubble
/// writes, so an open assistant changes its clothes live.
class AssistantSkinSetting extends StatefulWidget {
  const AssistantSkinSetting({super.key});

  @override
  AssistantSkinSettingState createState() => AssistantSkinSettingState();
}

class AssistantSkinSettingState extends State<AssistantSkinSetting> {
  AssistantCharacter character = kBellamyCharacter;
  String skin = kBellamyCharacter.skins.first.name;
  StreamSubscription? _setting;
  StreamSubscription? _characterSetting;

  @override
  void initState() {
    super.initState();
    if (!isDesktop) return;
    _loadCharacter();
    _characterSetting = $settingsManager.listenValue<String>(
      kAssistantSkinKey,
      (value) => _showCharacter(assistantCharacterNamed(value)),
    );
  }

  Future<void> _loadCharacter() async {
    final stored = await $settingsManager.getValue<String>(kAssistantSkinKey);
    await _showCharacter(assistantCharacterNamed(stored));
  }

  /// Switch to the looks of [next] and follow the setting that keeps its choice.
  Future<void> _showCharacter(AssistantCharacter next) async {
    if (!mounted) return;
    _setting?.cancel();
    _setting = $settingsManager.listenValue<String>(next.skinKey, (value) {
      if (!mounted) return;
      setState(() => skin = next.skinNamed(value).name);
    });
    setState(() {
      character = next;
      skin = next.skins.first.name;
    });
    final stored = await $settingsManager.getValue<String>(next.skinKey);
    if (!mounted || character != next) return;
    setState(() => skin = next.skinNamed(stored).name);
  }

  Future<void> _updateSkin(String value) async {
    setState(() => skin = value);
    await $settingsManager.setValue(character.skinKey, value);
  }

  @override
  void dispose() {
    _setting?.cancel();
    _characterSetting?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    // The assistant only lives on desktops.
    if (!isDesktop) return const SizedBox.shrink();

    final s = S.of(context);
    return SettingsBoxComboBox<String>(
      title: s.assistantSkin,
      subtitle: character == kHawkinCharacter
          ? s.assistantSkinHandSubtitle
          : s.assistantSkinSubtitle,
      value: skin,
      items: [
        for (final entry in character.skins)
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
