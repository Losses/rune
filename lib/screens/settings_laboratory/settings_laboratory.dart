import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/l10n.dart';
import '../../utils/platform.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import '../../widgets/settings/settings_group.dart';
import '../../widgets/settings/settings_scroll_view.dart';
import '../../widgets/unavailable_page_on_band.dart';

import 'widgets/settings/branding_animation_settings.dart';
import 'widgets/settings/cafe_mode_settings.dart';
import 'widgets/settings/cover_wall_richness_settings.dart';
import 'widgets/settings/database_maintenance_settings.dart';
import 'widgets/settings/force_zune_settings.dart';
import 'widgets/settings/fs_self_test_settings.dart';
import 'widgets/settings/library_cover_wallpaper_settings.dart';
import 'widgets/settings/mild_spectrum_settings.dart';
import 'widgets/settings/roaming_artist_spacing_settings.dart';
import 'widgets/settings/tray_icon_color_mode_settings.dart';
import 'widgets/settings/visualizer_diagnostics_settings.dart';
import 'widgets/settings/visualizer_lab_settings.dart';
import 'widgets/settings/visualizer_tier_settings.dart';

class SettingsLaboratory extends StatelessWidget {
  const SettingsLaboratory({super.key});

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
                CoverWallRichnessSettings(),
                LibraryCoverWallpaperSettings(),
                ForceZuneSettings(),
                MildSpectrumSettings(),
                TrayIconColorModeSettings(),
              ],
            ),
            SettingsGroup(
              title: s.playback,
              children: const [
                BrandingAnimationSettings(),
                CafeModeSettings(),
                RoamingArtistSpacingSettings(),
              ],
            ),
            SettingsGroup(
              title: s.visualizer,
              children: const [
                VisualizerTierSettings(),
                VisualizerDiagnosticsSettings(),
                VisualizerLabSettings(),
              ],
            ),
            SettingsGroup(
              title: s.system,
              children: [
                const DatabaseMaintenanceSettings(),
                // Apple TV has no folder for the user to pick.
                if (!isTvOS) const FsSelfTestSettings(),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
