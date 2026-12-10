import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';
import '../../constants/settings_manager.dart';

/// Pushes the persisted built-in mix visibility settings to the Rust hub.
Future<void> setMixVisibilityConfig() async {
  final showSemanticStations =
      await $settingsManager.getValue<bool>(kShowSemanticStationsKey) ?? true;
  final showLegacyAcousticMixes =
      await $settingsManager.getValue<bool>(kShowLegacyAcousticMixesKey) ??
      true;
  final hideSparseStations =
      await $settingsManager.getValue<bool>(kHideSparseStationsKey) ?? true;

  SetMixVisibilityConfigRequest(
    showSemanticStations: showSemanticStations,
    showLegacyAcousticMixes: showLegacyAcousticMixes,
    hideSparseStations: hideSparseStations,
  ).sendSignalToRust();
}
