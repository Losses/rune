import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/api/register_device_on_server.dart';
import '../../../utils/router/navigation.dart';

import '../widgets/fingerprint_quiz_dialog.dart';

Future<FingerprintAnswer?> showFingerprintQuizDialog(
  BuildContext context,
  String host, {
  FingerprintLoader? loadFingerprint,
  PairingRegistrar registerDevice = registerDeviceOnServer,
}) {
  return $showModal<FingerprintAnswer?>(
    context,
    (context, $close) => FingerprintQuizDialog(
      host: host,
      $close: $close,
      loadFingerprint:
          loadFingerprint ??
          (targetHost) => initiatePairingForHost(
            targetHost,
            registerDevice: registerDevice,
          ),
    ),
    contentScrolls: true,
    barrierDismissible: false,
    dismissWithEsc: false,
  );
}
