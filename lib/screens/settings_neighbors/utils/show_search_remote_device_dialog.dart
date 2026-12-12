import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/api/fetch_server_certificate.dart';
import '../../../utils/api/register_device_on_server.dart';
import '../../../utils/router/navigation.dart';
import '../../../bindings/bindings.dart';

import '../widgets/fingerprint_quiz_dialog.dart';
import '../widgets/search_remote_device_dialog.dart';
import 'show_fingerprint_quiz_dialog.dart';

List<String> _dedupedAddresses(Iterable<String> addresses) {
  final candidates = <String>[];
  final seen = <String>{};
  for (final raw in addresses) {
    final address = raw.trim();
    if (address.isNotEmpty && seen.add(address)) {
      candidates.add(address);
    }
  }
  return candidates;
}

/// Probes each candidate address in [addresses] in order until one returns a
/// server certificate fingerprint, rethrowing the last error if all fail.
Future<String> fetchServerCertificateFromAddresses(
  Iterable<String> addresses, {
  FingerprintLoader loadFingerprint = fetchServerCertificate,
}) async {
  final candidates = _dedupedAddresses(addresses);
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

/// Probes [addresses] for the server certificate fingerprint and notifies the
/// responder before showing the quiz whenever the live certificate matches
/// [expectedFingerprint] (or when no expected fingerprint is specified).
Future<String> initiatePairingFromAddresses(
  Iterable<String> addresses, {
  String? expectedFingerprint,
  FingerprintLoader loadFingerprint = fetchServerCertificate,
  PairingRegistrar registerDevice = registerDeviceOnServer,
}) async {
  final candidates = _dedupedAddresses(addresses);
  final fingerprint = await fetchServerCertificateFromAddresses(
    candidates,
    loadFingerprint: loadFingerprint,
  );
  if (expectedFingerprint == null || fingerprint == expectedFingerprint) {
    await registerDevice(candidates, fingerprint);
  }
  return fingerprint;
}

Future<(DiscoveredDeviceMessage, bool?)?> showSearchRemoteDeviceDialog(
  BuildContext context, {
  FingerprintLoader loadFingerprint = fetchServerCertificate,
  PairingRegistrar registerDevice = registerDeviceOnServer,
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
    loadFingerprint: (_) => initiatePairingFromAddresses(
      device.addresses,
      expectedFingerprint: device.fingerprint,
      loadFingerprint: loadFingerprint,
      registerDevice: registerDevice,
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
