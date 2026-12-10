import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';
import '../../constants/settings_manager.dart';

const String kDefaultRoamingEngine = 'auto';
const int kDefaultRoamingArtistSpacing = 3;

Future<void> setRoamingConfig() async {
  final engine =
      await $settingsManager.getValue<String>(kRoamingEngineKey) ??
      kDefaultRoamingEngine;
  final artistSpacing =
      await $settingsManager.getValue<int>(kRoamingArtistSpacingKey) ??
      kDefaultRoamingArtistSpacing;

  SetRoamingConfigRequest(
    engine: engine,
    artistSpacing: artistSpacing < 0 ? 0 : artistSpacing,
  ).sendSignalToRust();
}
