import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/platform.dart';
import '../../../widgets/settings/settings_box_toggle.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';

/// The toggle for the agent's track announcements. It writes the same setting
/// the agent's options bubble writes, so an open agent reacts live.
class AssistantAnnounceSetting extends StatefulWidget {
  const AssistantAnnounceSetting({super.key});

  @override
  AssistantAnnounceSettingState createState() => AssistantAnnounceSettingState();
}

class AssistantAnnounceSettingState extends State<AssistantAnnounceSetting> {
  bool announceTrack = false;

  @override
  void initState() {
    super.initState();
    if (isDesktop) _loadAnnounceTrack();
  }

  Future<void> _loadAnnounceTrack() async {
    final stored =
        await $settingsManager.getValue<bool>(kAgentAnnounceTrackKey);
    if (!mounted) return;
    setState(() {
      announceTrack = stored ?? false;
    });
  }

  Future<void> _updateAnnounceTrack(bool value) async {
    setState(() {
      announceTrack = value;
    });
    await $settingsManager.setValue(kAgentAnnounceTrackKey, value);
  }

  @override
  Widget build(BuildContext context) {
    // The agent only lives on desktops.
    if (!isDesktop) return const SizedBox.shrink();

    final s = S.of(context);
    return SettingsBoxToggle(
      title: s.assistantAnnounce,
      subtitle: s.assistantAnnounceSubtitle,
      value: announceTrack,
      onChanged: _updateAnnounceTrack,
    );
  }
}