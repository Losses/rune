import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../bindings/bindings.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';
import '../../../screens/collection/utils/collection_data_provider.dart';
import '../../../utils/api/set_mix_visibility_config.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_box_toggle.dart';

class MixVisibilitySettings extends StatefulWidget {
  const MixVisibilitySettings({super.key});

  @override
  State<MixVisibilitySettings> createState() => _MixVisibilitySettingsState();
}

class _MixVisibilitySettingsState extends State<MixVisibilitySettings> {
  bool _showSemanticStations = true;
  bool _showLegacyAcousticMixes = true;
  bool _hideSparseStations = true;

  @override
  void initState() {
    super.initState();
    _loadSettings();
  }

  Future<void> _loadSettings() async {
    final showSemantic =
        await $settingsManager.getValue<bool>(kShowSemanticStationsKey) ?? true;
    final showLegacy =
        await $settingsManager.getValue<bool>(kShowLegacyAcousticMixesKey) ??
        true;
    final hideSparse =
        await $settingsManager.getValue<bool>(kHideSparseStationsKey) ?? true;
    if (!mounted) return;
    setState(() {
      _showSemanticStations = showSemantic;
      _showLegacyAcousticMixes = showLegacy;
      _hideSparseStations = hideSparse;
    });
  }

  Future<void> _updateSetting(String key, bool value) async {
    await $settingsManager.setValue<bool>(key, value);
    await setMixVisibilityConfig();
    CollectionCache().clearType(CollectionType.mix);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: const EdgeInsets.only(top: 8, bottom: 2, left: 6, right: 6),
          child: Text(s.builtInMixes),
        ),
        SettingsBoxToggle(
          title: s.semanticStations,
          subtitle: s.semanticStationsSubtitle,
          value: _showSemanticStations,
          onChanged: (value) {
            setState(() => _showSemanticStations = value);
            unawaited(_updateSetting(kShowSemanticStationsKey, value));
          },
        ),
        SettingsBoxToggle(
          title: s.hideSparseStations,
          subtitle: s.hideSparseStationsSubtitle,
          value: _hideSparseStations,
          onChanged: (value) {
            setState(() => _hideSparseStations = value);
            unawaited(_updateSetting(kHideSparseStationsKey, value));
          },
        ),
        SettingsBoxToggle(
          title: s.legacyAcousticMixes,
          subtitle: s.legacyAcousticMixesSubtitle,
          value: _showLegacyAcousticMixes,
          onChanged: (value) {
            setState(() => _showLegacyAcousticMixes = value);
            unawaited(_updateSetting(kShowLegacyAcousticMixesKey, value));
          },
        ),
      ],
    );
  }
}
