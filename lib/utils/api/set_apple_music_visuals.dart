import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';

import '../settings_manager.dart';

void _send(SetAppleMusicVisuals message) => message.sendSignalToRust();

/// Tells Rust that the user chose whether the visuals follow what Apple Music
/// plays here. Turned on, macOS asks for its permission now.
void setAppleMusicVisuals(
  bool enabled, {
  void Function(SetAppleMusicVisuals message) send = _send,
}) => send(SetAppleMusicVisuals(enabled: enabled, askPermission: enabled));

/// Tells Rust what was saved in the settings, without a question to the user.
Future<void> applySavedAppleMusicVisuals({
  void Function(SetAppleMusicVisuals message) send = _send,
}) async {
  final saved = await SettingsManager().getValue<bool>(kAppleMusicVisualsKey);
  send(SetAppleMusicVisuals(enabled: saved == true, askPermission: false));
}
