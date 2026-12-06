import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/settings_page_padding.dart';
import '../../widgets/unavailable_page_on_band.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';

import 'widgets/assistant_enable_setting.dart';
import 'widgets/assistant_announce_setting.dart';
import 'widgets/assistant_skin_setting.dart';

/// The Assistant settings page: the desktop assistant's enable toggle, its
/// track-announcement toggle and the sheep's outfit. The character picker stays
/// hidden while only one character catalog exists.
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
                AssistantAnnounceSetting(),
                AssistantSkinSetting(),
              ],
            ),
          ),
        ),
      ),
    );
  }
}