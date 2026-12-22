import '../../../utils/api/request_failure.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/api/fetch_server_certificate.dart';
import '../../../utils/api/register_device_on_server.dart';
import '../../../widgets/fingerprint/fingerprint_quiz.dart';
import '../../../widgets/no_shortcuts.dart';

/// Reads the certificate fingerprint a device at [host] presents.
typedef FingerprintLoader = Future<String> Function(String host);

/// Sends a pairing registration request to [hosts] pinned to [fingerprint].
typedef PairingRegistrar =
    Future<void> Function(List<String> hosts, String fingerprint);

/// Fetches the server certificate fingerprint at [host] and notifies the
/// responder before the fingerprint quiz is shown, without trusting the server
/// locally.
Future<String> initiatePairingForHost(
  String host, {
  FingerprintLoader loadFingerprint = fetchServerCertificate,
  PairingRegistrar registerDevice = registerDeviceOnServer,
}) async {
  final fingerprint = await loadFingerprint(host);
  await registerDevice([host], fingerprint);
  return fingerprint;
}

/// The user's answer and the certificate fingerprint they checked it against.
class FingerprintAnswer {
  const FingerprintAnswer({required this.fingerprint, required this.correct});

  final String fingerprint;
  final bool correct;
}

class FingerprintQuizDialog extends StatefulWidget {
  const FingerprintQuizDialog({
    super.key,
    required this.$close,
    required this.host,
    this.loadFingerprint = initiatePairingForHost,
  });

  final String host;
  final void Function(FingerprintAnswer?) $close;

  /// Reads the fingerprint to check against; defaults to the real lookup.
  final FingerprintLoader loadFingerprint;

  @override
  FingerprintQuizDialogState createState() => FingerprintQuizDialogState();
}

class FingerprintQuizDialogState extends State<FingerprintQuizDialog> {
  late Future<String> _fingerprintFuture;

  @override
  void initState() {
    super.initState();
    _fingerprintFuture = widget.loadFingerprint(widget.host);
  }

  void _handleAnswer(String fingerprint, bool correct) {
    widget.$close(
      FingerprintAnswer(fingerprint: fingerprint, correct: correct),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);

    return NoShortcuts(
      ContentDialog(
        title: Column(
          children: [SizedBox(height: 8), Text(S.of(context).pairingTitle)],
        ),
        content: SingleChildScrollView(
          child: FutureBuilder<String>(
            future: _fingerprintFuture,
            builder: (context, snapshot) {
              if (snapshot.connectionState == ConnectionState.waiting) {
                return Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    const ProgressRing(),
                    const SizedBox(height: 16),
                    Text(s.pairingLoading),
                  ],
                );
              }
              if (snapshot.hasError) {
                return Text(
                  requestErrorText(S.of(context), snapshot.error!),
                  style: TextStyle(height: 1.4),
                );
              }
              return Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Text(s.pairingInstructions, style: TextStyle(height: 1.4)),
                  const SizedBox(height: 24),
                  FingerprintQuiz(
                    fingerprint: snapshot.data!,
                    onAnswer: (correct) =>
                        _handleAnswer(snapshot.data!, correct),
                  ),
                ],
              );
            },
          ),
        ),
        actions: [
          Button(onPressed: () => widget.$close(null), child: Text(s.cancel)),
        ],
      ),
    );
  }
}
