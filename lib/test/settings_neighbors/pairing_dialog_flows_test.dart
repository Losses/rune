import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/l10n/app_localizations_en.dart';
import 'package:rune/screens/settings_neighbors/utils/show_search_remote_device_dialog.dart';
import 'package:rune/screens/settings_neighbors/widgets/add_remote_device_dialog.dart';
import 'package:rune/screens/settings_neighbors/widgets/fingerprint_quiz_dialog.dart';
import 'package:rune/utils/add_library_flows.dart';
import 'package:rune/widgets/fingerprint/fingerprint_quiz.dart';

void main() {
  final s = AppLocalizationsEn();

  testWidgets('manual add shows pairing failure dialog on wrong quiz answer', (
    tester,
  ) async {
    var closed = false;
    var trusted = false;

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
          trustDevice: (_, _) async => trusted = true,
          registerDevice: (_, _) async {},
        ),
      ),
    );

    await tester.tap(find.widgetWithText(FilledButton, s.addConnection));
    await tester.pumpAndSettle();

    expect(closed, isFalse);
    expect(trusted, isFalse);
    expect(find.text(s.pairingFailureTitle), findsOneWidget);
    expect(find.text(s.pairingFailureMessage), findsOneWidget);
  });

  testWidgets('manual add does not trust server when quiz is cancelled', (
    tester,
  ) async {
    var closed = false;
    var trusted = false;

    await tester.pumpWidget(
      FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: AddRemoteDeviceDialog(
          navigateIfFailed: false,
          $close: (_) => closed = true,
          showFingerprintQuiz: (_, _) async => null,
          trustDevice: (_, _) async => trusted = true,
          registerDevice: (_, _) async {},
        ),
      ),
    );

    await tester.tap(find.widgetWithText(FilledButton, s.addConnection));
    await tester.pumpAndSettle();

    expect(closed, isFalse);
    expect(trusted, isFalse);
  });

  testWidgets('manual add trusts server only after quiz succeeds', (
    tester,
  ) async {
    final events = <String>[];
    bool? closedResult;

    await tester.pumpWidget(
      FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: AddRemoteDeviceDialog(
          navigateIfFailed: false,
          $close: (result) => closedResult = result,
          showFingerprintQuiz: (_, host) async {
            events.add('quiz:$host');
            return const FingerprintAnswer(
              fingerprint: 'peer-fingerprint',
              correct: true,
            );
          },
          trustDevice: (fingerprint, hosts) async =>
              events.add('trust:$fingerprint:${hosts.single}'),
          registerDevice: (hosts, fingerprint) async =>
              events.add('register:$fingerprint:${hosts.single}'),
        ),
      ),
    );

    await tester.tap(find.widgetWithText(FilledButton, s.addConnection));
    await tester.pumpAndSettle();

    expect(closedResult, isTrue);
    expect(events, [
      'quiz:localhost:7863',
      'trust:peer-fingerprint:localhost:7863',
      'register:peer-fingerprint:localhost:7863',
    ]);
  });

  testWidgets(
    'manual add forwards registerDevice into quiz and skips redundant post-quiz registration',
    (tester) async {
      tester.view.physicalSize = const Size(800, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final events = <String>[];
      bool? closedResult;
      const fingerprint = 'A1B2C3D4E5F60718293A4B5C6D7E8F90';

      await tester.pumpWidget(
        FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: AddRemoteDeviceDialog(
            navigateIfFailed: false,
            $close: (result) => closedResult = result,
            loadFingerprint: (host) async {
              events.add('fetch:$host');
              return fingerprint;
            },
            registerDevice: (hosts, fp) async {
              events.add('register:$fp:${hosts.single}');
            },
            trustDevice: (fp, hosts) async {
              events.add('trust:$fp:${hosts.single}');
            },
          ),
        ),
      );

      await tester.tap(find.widgetWithText(FilledButton, s.addConnection));
      await tester.pumpAndSettle();

      // Pre-quiz registration already ran before the quiz appeared.
      expect(events, [
        'fetch:localhost:7863',
        'register:$fingerprint:localhost:7863',
      ]);

      final quiz = tester.widget<FingerprintQuiz>(find.byType(FingerprintQuiz));
      quiz.onAnswer(true);
      await tester.pumpAndSettle();

      expect(closedResult, isTrue);
      // Trust runs after the quiz passes; registerDevice is not called twice.
      expect(events, [
        'fetch:localhost:7863',
        'register:$fingerprint:localhost:7863',
        'trust:$fingerprint:localhost:7863',
      ]);
    },
  );

  test(
    'initiatePairingForHost notifies responder before returning fingerprint',
    () async {
      final events = <String>[];

      final fingerprint = await initiatePairingForHost(
        '192.168.1.42:7863',
        loadFingerprint: (host) async {
          events.add('fetch:$host');
          return 'peer-fp-123';
        },
        registerDevice: (hosts, fp) async {
          events.add('notify:$fp:${hosts.join(",")}');
        },
      );

      expect(fingerprint, 'peer-fp-123');
      expect(events, [
        'fetch:192.168.1.42:7863',
        'notify:peer-fp-123:192.168.1.42:7863',
      ]);
    },
  );

  test(
    'initiatePairingFromAddresses notifies responder only when fingerprint matches',
    () async {
      final events = <String>[];

      final matched = await initiatePairingFromAddresses(
        ['[fe80::1]:7863', '192.168.1.42:7863'],
        expectedFingerprint: 'expected-fp',
        loadFingerprint: (address) async {
          events.add('fetch:$address');
          if (address == '[fe80::1]:7863') {
            throw Exception('unreachable');
          }
          return 'expected-fp';
        },
        registerDevice: (hosts, fp) async {
          events.add('notify:$fp:${hosts.join(",")}');
        },
      );

      expect(matched, 'expected-fp');
      expect(events, [
        'fetch:[fe80::1]:7863',
        'fetch:192.168.1.42:7863',
        'notify:expected-fp:[fe80::1]:7863,192.168.1.42:7863',
      ]);

      final mismatchEvents = <String>[];
      final mismatched = await initiatePairingFromAddresses(
        ['192.168.1.42:7863'],
        expectedFingerprint: 'expected-fp',
        loadFingerprint: (_) async => 'unexpected-fp',
        registerDevice: (hosts, fp) async {
          mismatchEvents.add('notify:$fp');
        },
      );

      expect(mismatched, 'unexpected-fp');
      expect(mismatchEvents, isEmpty);
    },
  );

  testWidgets(
    'FingerprintQuizDialog waits for responder notification before showing quiz',
    (tester) async {
      tester.view.physicalSize = const Size(800, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final notifyGate = Completer<void>();
      var notified = false;

      await tester.pumpWidget(
        FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: FingerprintQuizDialog(
            host: '192.168.1.42:7863',
            $close: (_) {},
            loadFingerprint: (host) => initiatePairingForHost(
              host,
              loadFingerprint: (_) async => 'A1B2C3D4E5F60718293A4B5C6D7E8F90',
              registerDevice: (_, _) async {
                notified = true;
                await notifyGate.future;
              },
            ),
          ),
        ),
      );
      await tester.pump();

      expect(notified, isTrue);
      expect(find.byType(FingerprintQuiz), findsNothing);
      expect(find.text(s.pairingLoading), findsOneWidget);

      notifyGate.complete();
      await tester.pumpAndSettle();

      expect(find.byType(FingerprintQuiz), findsOneWidget);
    },
  );

  testWidgets('pairRuneDevice does not trust server when quiz fails or cancels', (
    tester,
  ) async {
    var trusted = false;
    var postQuizRegistered = false;
    bool? quizOutcome = false;

    const device = DiscoveredDeviceMessage(
      alias: 'Studio',
      deviceModel: 'Desktop',
      deviceType: DeviceTypeMessage.desktop,
      fingerprint: 'peer-fp',
      lastSeenUnixEpoch: 0,
      addresses: ['192.168.1.42:7863'],
    );

    await tester.pumpWidget(
      FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Builder(
          builder: (context) => Button(
            onPressed: () => pairRuneDevice(
              context,
              showSearch: (_) async => (device, quizOutcome),
              trustDevice: (_, _) async => trusted = true,
              registerDevice: (_, _) async => postQuizRegistered = true,
            ),
            child: const Text('Pair'),
          ),
        ),
      ),
    );

    await tester.tap(find.text('Pair'));
    await tester.pumpAndSettle();
    expect(trusted, isFalse);
    expect(postQuizRegistered, isFalse);
    expect(find.text(s.pairingFailureTitle), findsOneWidget);

    await tester.tap(find.widgetWithText(Button, s.close));
    await tester.pumpAndSettle();

    quizOutcome = null;
    await tester.tap(find.text('Pair'));
    await tester.pumpAndSettle();
    expect(trusted, isFalse);
    expect(postQuizRegistered, isFalse);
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
