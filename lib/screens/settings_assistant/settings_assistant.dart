import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/settings_page_padding.dart';
import '../../widgets/unavailable_page_on_band.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';

import 'widgets/assistant_enable_setting.dart';
import 'widgets/assistant_character_setting.dart';
import 'widgets/assistant_announce_setting.dart';

/// The Assistant settings page: the desktop assistant's enable toggle, character
/// picker and track-announcement toggle.
class SettingsAssistantPage extends StatelessWidget {
  const SettingsAssistantPage({super.key});

  @override
  Widget build(BuildContext context) {
    return PageContentFrame(
      builder: (context) => UnavailablePageOnBand(
        child: SettingsPagePadding(
          child: SingleChildScrollView(
            padding: getScrollContainerPadding(context),
            child: const Column(
              children: [
                AssistantEnableSetting(),
                AssistantCharacterSetting(),
                AssistantAnnounceSetting(),
              ],
            ),
          ),
        ),
      ),
    );
  }
}