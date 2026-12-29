import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/l10n.dart';
import '../../widgets/settings/settings_group.dart';
import '../../widgets/settings/settings_scroll_view.dart';
import '../../widgets/unavailable_page_on_band.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';

import 'widgets/assistant_enable_setting.dart';
import 'widgets/assistant_announce_setting.dart';
import 'widgets/assistant_character_setting.dart';
import 'widgets/assistant_skin_setting.dart';

/// The Assistant settings page: the desktop assistant's enable toggle, its
/// character, its track-announcement toggle and the character's look.
class SettingsAssistantPage extends StatelessWidget {
  const SettingsAssistantPage({super.key});

  @override
  Widget build(BuildContext context) {
    return PageContentFrame(
      builder: (context) => UnavailablePageOnBand(
        child: SettingsScrollView(
          children: [
            SettingsGroup(
              title: S.of(context).assistant,
              children: const [
                AssistantEnableSetting(),
                AssistantCharacterSetting(),
                AssistantAnnounceSetting(),
                AssistantSkinSetting(),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
