import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../providers/visualizer_scenes.dart';
import '../../../utils/l10n.dart';
import '../../../utils/visualizer_supported.dart';
import '../../../widgets/settings/settings_box_combo_box.dart';

/// How City Craft shows the lyrics. Left out where the scenes are: without a
/// GPU for them, or until that is known.
class CityLyricsSetting extends StatelessWidget {
  const CityLyricsSetting({super.key});

  @override
  Widget build(BuildContext context) {
    final (gpu, cityLyrics) = context
        .select<VisualizerScenesProvider, (bool?, CityLyrics)>(
          (p) => (p.gpu, p.cityLyrics),
        );
    if (!isVisualizerSupported || gpu != true) {
      return const SizedBox.shrink();
    }

    final s = S.of(context);
    return SettingsBoxComboBox<CityLyrics>(
      title: s.cityLyrics,
      subtitle: s.cityLyricsSubtitle,
      value: cityLyrics,
      items: [
        SettingsBoxComboBoxItem(value: CityLyrics.off, title: s.disable),
        SettingsBoxComboBoxItem(
          value: CityLyrics.projected,
          title: s.cityLyricsProjected,
        ),
        SettingsBoxComboBoxItem(
          value: CityLyrics.standing,
          title: s.cityLyricsStanding,
        ),
      ],
      onChanged: (value) {
        if (value != null) {
          context.read<VisualizerScenesProvider>().setCityLyrics(value);
        }
      },
    );
  }
}
