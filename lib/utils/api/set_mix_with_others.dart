import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';

import '../platform.dart';
import '../settings_manager.dart';

void setMixWithOthers() async {
  // Apple TV never mixes, whatever a stored setting says: see
  // MixWithOthersSetting.
  final enabled =
      !isTvOS &&
      await SettingsManager().getValue<bool?>(kMixWithOthersKey) == true;

  SetMixWithOthersRequest(enabled: enabled).sendSignalToRust();
}
