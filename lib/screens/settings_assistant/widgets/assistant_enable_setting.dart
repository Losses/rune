import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/platform.dart';
import '../../../widgets/settings/settings_box_toggle.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';

/// The toggle that shows or hides the desktop assistant. It persists the choice;
/// the app opens or closes the assistant window as the setting changes.
class AssistantEnableSetting extends StatefulWidget {
  const AssistantEnableSetting({super.key});

  @override
  AssistantEnableSettingState createState() => AssistantEnableSettingState();
}

class AssistantEnableSettingState extends State<AssistantEnableSetting> {
  bool assistantEnabled = false;

  @override
  void initState() {
    super.initState();
    if (isDesktop) _loadAssistantEnabled();
  }

  Future<void> _loadAssistantEnabled() async {
    final stored = await $settingsManager.getValue<bool>(kAssistantEnabledKey);
    if (!mounted) return;
    setState(() {
      assistantEnabled = stored ?? false;
    });
  }

  Future<void> _updateAssistantEnabled(bool value) async {
    setState(() {
      assistantEnabled = value;
    });
    await $settingsManager.setValue(kAssistantEnabledKey, value);
  }

  @override
  Widget build(BuildContext context) {
    // The assistant only lives on desktops.
    if (!isDesktop) return const SizedBox.shrink();

    final s = S.of(context);
    return SettingsBoxToggle(
      title: s.assistantEnable,
      subtitle: s.assistantEnableSubtitle,
      value: assistantEnabled,
      onChanged: _updateAssistantEnabled,
    );
  }
}