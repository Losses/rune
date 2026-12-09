import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/l10n/app_localizations_en.dart';
import 'package:rune/screens/settings_neighbors/utils/show_search_remote_device_dialog.dart';
import 'package:rune/screens/settings_neighbors/widgets/add_remote_device_dialog.dart';
import 'package:rune/screens/settings_neighbors/widgets/fingerprint_quiz_dialog.dart';

void main() {
  final s = AppLocalizationsEn();

  testWidgets('manual add shows pairing failure dialog on wrong quiz answer', (
    tester,
  ) async {
    var closed = false;

    await tester.pumpWidget(
      FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: AddRemoteDeviceDialog(
          navigateIfFailed: false,
          $close: (_) => closed = true,
          showFingerprintQuiz: (_, _) async => const FingerprintAnswer(
            fingerprint: 'peer-fingerprint',
            correct: false,
          ),
        ),
      ),
    );

    await tester.tap(find.widgetWithText(FilledButton, s.addConnection));
    await tester.pumpAndSettle();

    expect(closed, isFalse);
    expect(find.text(s.pairingFailureTitle), findsOneWidget);
    expect(find.text(s.pairingFailureMessage), findsOneWidget);
  });

  test(
    'fetchServerCertificateFromAddresses falls back across candidate addresses',
    () async {
      final probed = <String>[];

      final fingerprint = await fetchServerCertificateFromAddresses(
        ['[fe80::1]:7863', '[fe80::1]:7863', '', '192.168.1.42:7863'],
        loadFingerprint: (address) async {
          probed.add(address);
          if (address == '[fe80::1]:7863') {
            throw Exception('network unreachable');
          }
          return 'expected-fingerprint';
        },
      );

      expect(fingerprint, 'expected-fingerprint');
      expect(probed, ['[fe80::1]:7863', '192.168.1.42:7863']);
    },
  );

  test(
    'fetchServerCertificateFromAddresses rethrows last error when all fail',
    () async {
      final probed = <String>[];

      await expectLater(
        fetchServerCertificateFromAddresses(
          ['10.0.0.2:7863', '192.168.1.42:7863'],
          loadFingerprint: (address) async {
            probed.add(address);
            throw StateError('failed for $address');
          },
        ),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            'failed for 192.168.1.42:7863',
          ),
        ),
      );

      expect(probed, ['10.0.0.2:7863', '192.168.1.42:7863']);
    },
  );
}
