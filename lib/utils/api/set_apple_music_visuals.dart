import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';

import '../settings_manager.dart';

/// Tells Rust whether the visuals follow what Apple Music plays here.
void setAppleMusicVisuals(bool enabled) =>
    SetAppleMusicVisuals(enabled: enabled).sendSignalToRust();

/// Tells Rust what was saved in the settings.
Future<void> applySavedAppleMusicVisuals() async => setAppleMusicVisuals(
  await SettingsManager().getValue<bool>(kAppleMusicVisualsKey) == true,
);
