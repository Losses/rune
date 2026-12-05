import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/platform.dart';
import '../../../widgets/settings/settings_box_toggle.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';

/// The toggle that shows or hides the desktop agent. It persists the choice;
/// the app opens or closes the agent window as the setting changes.
class AssistantEnableSetting extends StatefulWidget {
  const AssistantEnableSetting({super.key});

  @override
  AssistantEnableSettingState createState() => AssistantEnableSettingState();
}

class AssistantEnableSettingState extends State<AssistantEnableSetting> {
  bool agentEnabled = true;

  @override
  void initState() {
    super.initState();
    if (isDesktop) _loadAgentEnabled();
  }

  Future<void> _loadAgentEnabled() async {
    final stored = await $settingsManager.getValue<bool>(kAgentEnabledKey);
    if (!mounted) return;
    setState(() {
      agentEnabled = stored ?? true;
    });
  }

  Future<void> _updateAgentEnabled(bool value) async {
    setState(() {
      agentEnabled = value;
    });
    await $settingsManager.setValue(kAgentEnabledKey, value);
  }

  @override
  Widget build(BuildContext context) {
    // The agent only lives on desktops.
    if (!isDesktop) return const SizedBox.shrink();

    final s = S.of(context);
    return SettingsBoxToggle(
      title: s.assistantEnable,
      subtitle: s.assistantEnableSubtitle,
      value: agentEnabled,
      onChanged: _updateAgentEnabled,
    );
  }
}