import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/api/fetch_server_certificate.dart';
import '../../../utils/router/navigation.dart';
import '../../../bindings/bindings.dart';

import '../widgets/fingerprint_quiz_dialog.dart';
import '../widgets/search_remote_device_dialog.dart';
import 'show_fingerprint_quiz_dialog.dart';

/// Probes each candidate address in [addresses] in order until one returns a
/// server certificate fingerprint, rethrowing the last error if all fail.
Future<String> fetchServerCertificateFromAddresses(
  Iterable<String> addresses, {
  FingerprintLoader loadFingerprint = fetchServerCertificate,
}) async {
  final candidates = <String>[];
  final seen = <String>{};
  for (final raw in addresses) {
    final address = raw.trim();
    if (address.isNotEmpty && seen.add(address)) {
      candidates.add(address);
    }
  }
  if (candidates.isEmpty) {
    throw StateError('No reachable addresses available for device');
  }

  Object? lastError;
  StackTrace? lastStackTrace;
  for (final address in candidates) {
    try {
      return await loadFingerprint(address);
    } catch (error, stackTrace) {
      lastError = error;
      lastStackTrace = stackTrace;
    }
  }
  Error.throwWithStackTrace(lastError!, lastStackTrace!);
}

Future<(DiscoveredDeviceMessage, bool?)?> showSearchRemoteDeviceDialog(
  BuildContext context, {
  FingerprintLoader loadFingerprint = fetchServerCertificate,
}) async {
  ModalRoute<DiscoveredDeviceMessage>? searchRoute;
  final device = await $showModal<DiscoveredDeviceMessage>(
    context,
    (dialogContext, $close) {
      searchRoute ??= ModalRoute.of<DiscoveredDeviceMessage>(dialogContext);
      return SearchRemoteDeviceDialog($close: $close);
    },
    barrierDismissible: false,
    dismissWithEsc: false,
  );
  // Let the search leave the navigator before opening the next dialog.
  await searchRoute?.completed;
  if (device == null || !context.mounted) return null;

  final primaryHost = device.addresses.isNotEmpty ? device.addresses.first : '';
  final answer = await showFingerprintQuizDialog(
    context,
    primaryHost,
    loadFingerprint: (_) => fetchServerCertificateFromAddresses(
      device.addresses,
      loadFingerprint: loadFingerprint,
    ),
  );
  if (!context.mounted) return null;

  // The certificate the user checked must be the one the device announced.
  return (
    device,
    answer == null
        ? null
        : answer.correct && answer.fingerprint == device.fingerprint,
  );
}
