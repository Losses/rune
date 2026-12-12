import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/router/navigation.dart';

import '../widgets/fingerprint_quiz_dialog.dart';

Future<FingerprintAnswer?> showFingerprintQuizDialog(
  BuildContext context,
  String host, {
  FingerprintLoader loadFingerprint = initiatePairingForHost,
}) {
  return $showModal<FingerprintAnswer?>(
    context,
    (context, $close) => FingerprintQuizDialog(
      host: host,
      $close: $close,
      loadFingerprint: loadFingerprint,
    ),
    barrierDismissible: false,
    dismissWithEsc: false,
  );
}
