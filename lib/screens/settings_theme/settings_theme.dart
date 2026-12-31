import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/l10n.dart';
import '../../widgets/settings/settings_group.dart';
import '../../widgets/settings/settings_scroll_view.dart';
import '../../widgets/unavailable_page_on_band.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';

import 'widgets/apple_music_visuals_setting.dart';
import 'widgets/city_lyrics_setting.dart';
import 'widgets/color_mode_setting.dart';
import 'widgets/interface_scale_setting.dart';
import 'widgets/library_home_setting.dart';
import 'widgets/lyrics_scene_setting.dart';
import 'widgets/media_controller_setting.dart';
import 'widgets/theme_color_setting.dart';
import 'widgets/window_size_setting.dart';
import 'widgets/dynamic_colors_setting.dart';
import 'widgets/branding_animation_setting.dart';
import 'widgets/remember_window_size_setting_state.dart';
import 'widgets/linux_custom_window_controls_setting.dart';
import 'widgets/visualizer_scenes_setting.dart';

class SettingsTheme extends StatefulWidget {
  const SettingsTheme({super.key});

  @override
  State<SettingsTheme> createState() => _SettingsThemeState();
}

class _SettingsThemeState extends State<SettingsTheme> {
  @override
  Widget build(BuildContext context) {
    final s = S.of(context);

    return PageContentFrame(
      builder: (context) => UnavailablePageOnBand(
        child: SettingsScrollView(
          children: [
            SettingsGroup(
              title: s.theme,
              children: const [
                ColorModeSetting(),
                ThemeColorSetting(),
                DynamicColorsSetting(),
                BrandingAnimationSetting(),
              ],
            ),
            SettingsGroup(
              title: s.settingsLayoutGroup,
              children: const [
                WindowSizeSetting(),
                RememberWindowSizeSetting(),
                LinuxCustomWindowControlsSetting(),
                InterfaceScaleSetting(),
                LibraryHomeSettingBlock(),
                MediaControllerSettingBlock(),
                VisualizerScenesSetting(),
                CityLyricsSetting(),
                LyricsSceneSetting(),
                AppleMusicVisualsSetting(),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
