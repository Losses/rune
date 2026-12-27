import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';

import '../settings_manager.dart';

/// Tells Rust whether the visuals follow what Apple Music plays here, as set in the settings.
Future<void> setAppleMusicVisuals() async {
  final enabled =
      await SettingsManager().getValue<bool>(kAppleMusicVisualsKey) == true;

  SetAppleMusicVisuals(enabled: enabled).sendSignalToRust();
}
