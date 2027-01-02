import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/l10n.dart';
import '../../widgets/settings/settings_group.dart';
import '../../widgets/settings/settings_scroll_view.dart';
import '../../widgets/unavailable_page_on_band.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';

import 'widgets/deduplicate_threshold_setting.dart';
import 'widgets/language_setting.dart';
import 'widgets/models_assets_setting.dart';
import 'widgets/performance_level_setting.dart';
import 'widgets/closing_window_behavior_setting.dart';

class SettingsAnalysis extends StatefulWidget {
  const SettingsAnalysis({super.key});

  @override
  State<SettingsAnalysis> createState() => _SettingsAnalysisState();
}

class _SettingsAnalysisState extends State<SettingsAnalysis> {
  @override
  Widget build(BuildContext context) {
    final s = S.of(context);

    return PageContentFrame(
      builder: (context) => UnavailablePageOnBand(
        child: SettingsScrollView(
          children: [
            SettingsGroup(
              title: s.system,
              children: const [
                LanguageSettingBlock(),
                PerformanceLevelSetting(),
                ClosingWindowBehaviorSetting(),
                DeduplicateThresholdSetting(),
              ],
            ),
            const ModelsAssetsSetting(),
          ],
        ),
      ),
    );
  }
}
