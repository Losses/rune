import 'dart:async';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/utils/hosted_player/desktop_apple_music_host.dart';
import 'package:rune/utils/hosted_player/hosted_player.dart';

Uint64 _otherRequestId(Uint64 requestId) =>
    Uint64.fromBigInt(requestId.toBigInt() + BigInt.from(999));

void main() {
  group('registerIfAvailable', () {
    test('returns a ManagedSignInHost when available and matches requestId', () async {
      final statusResponses =
          StreamController<DesktopAppleMusicStatusResponse>.broadcast();
      final changes = StreamController<DesktopAppleMusicHostChanged>.broadcast();
      addTearDown(statusResponses.close);
      addTearDown(changes.close);

      final host = await DesktopAppleMusicHost.registerIfAvailable(
        sendStatus: (request) {
          statusResponses.add(
            DesktopAppleMusicStatusResponse(
              requestId: _otherRequestId(request.requestId),
              available: false,
              canAuthorize: false,
              canPlay: false,
              authorized: false,
              online: false,
            ),
          );
          statusResponses.add(
            DesktopAppleMusicStatusResponse(
              requestId: request.requestId,
              available: true,
              canAuthorize: true,
              canPlay: true,
              authorized: false,
              online: true,
            ),
          );
        },
        statusResponses: statusResponses.stream,
        hostChanges: changes.stream,
      );

      expect(host, isNotNull);
      addTearDown(host!.dispose);
      expect(host, isA<ManagedSignInHost>());
      expect(host, isA<NetworkReportingHost>());
      expect(host, isNot(isA<SelfReportingHost>()));
      expect(host.allowInteractiveStartupPrompt, isFalse);
      expect(host.canAuthorize, isTrue);
      expect(host.canPlayHere, isTrue);
      expect(host.authorized, isFalse);
      expect(host.online, isTrue);

      final emitted = <Map<String, dynamic>>[];
      host.handle({'host': 'appleMusic', 'action': 'start'}, emitted.add);
      expect(emitted, isEmpty);
    });

    test('returns null when host reports unavailable', () async {
      final statusResponses =
          StreamController<DesktopAppleMusicStatusResponse>.broadcast();
      addTearDown(statusResponses.close);

      final host = await DesktopAppleMusicHost.registerIfAvailable(
        sendStatus: (request) {
          statusResponses.add(
            DesktopAppleMusicStatusResponse(
              requestId: request.requestId,
              available: false,
              canAuthorize: false,
              canPlay: false,
              authorized: false,
              online: true,
              failureReason: 'no_supported_browser',
            ),
          );
        },
        statusResponses: statusResponses.stream,
      );

      expect(host, isNull);
    });

    test('waits for in-flight node initialization before starting status timeout', () async {
      final statusResponses =
          StreamController<DesktopAppleMusicStatusResponse>.broadcast();
      final changes = StreamController<DesktopAppleMusicHostChanged>.broadcast();
      addTearDown(statusResponses.close);
      addTearDown(changes.close);

      final nodeInit = Completer<bool>();
      var sentStatusCount = 0;
      final future = DesktopAppleMusicHost.registerIfAvailable(
        timeout: const Duration(milliseconds: 25),
        waitForNode: () => nodeInit.future,
        sendStatus: (request) {
          sentStatusCount += 1;
          statusResponses.add(
            DesktopAppleMusicStatusResponse(
              requestId: request.requestId,
              available: true,
              canAuthorize: true,
              canPlay: true,
              authorized: false,
              online: true,
            ),
          );
        },
        statusResponses: statusResponses.stream,
        hostChanges: changes.stream,
      );

      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(sentStatusCount, 0);
      nodeInit.complete(true);

      final host = await future;
      expect(host, isNotNull);
      addTearDown(host!.dispose);
      expect(sentStatusCount, 1);
    });

    test('returns null when node initialization fails', () async {
      var sentStatus = false;
      final host = await DesktopAppleMusicHost.registerIfAvailable(
        waitForNode: () async => false,
        sendStatus: (_) => sentStatus = true,
      );
      expect(host, isNull);
      expect(sentStatus, isFalse);
    });

    test('returns null on timeout', () async {
      final statusResponses =
          StreamController<DesktopAppleMusicStatusResponse>.broadcast();
      addTearDown(statusResponses.close);

      final host = await DesktopAppleMusicHost.registerIfAvailable(
        timeout: const Duration(milliseconds: 20),
        sendStatus: (_) {},
        statusResponses: statusResponses.stream,
      );

      expect(host, isNull);
    });

    test('returns null when status stream closes before answering', () async {
      final statusResponses =
          StreamController<DesktopAppleMusicStatusResponse>.broadcast();

      final host = await DesktopAppleMusicHost.registerIfAvailable(
        sendStatus: (_) => unawaited(statusResponses.close()),
        statusResponses: statusResponses.stream,
      );

      expect(host, isNull);
    });
  });

  group('authorize', () {
    late StreamController<DesktopAppleMusicAuthorizeResponse> responses;
    late StreamController<DesktopAppleMusicHostChanged> changes;
    late List<DesktopAppleMusicAuthorizeRequest> sent;
    late DesktopAppleMusicHost host;

    setUp(() {
      responses =
          StreamController<DesktopAppleMusicAuthorizeResponse>.broadcast();
      changes = StreamController<DesktopAppleMusicHostChanged>.broadcast();
      sent = [];
      host = DesktopAppleMusicHost(
        canAuthorize: true,
        canPlayHere: true,
        authorized: false,
        online: true,
        sendAuthorize: sent.add,
        authorizeResponses: responses.stream,
        hostChanges: changes.stream,
      );
    });

    tearDown(() async {
      host.dispose();
      await responses.close();
      await changes.close();
    });

    test('returns tokens for matching requestId and normalizes empty developerToken', () async {
      final future = host.authorize(interactive: true);
      expect(sent, hasLength(1));
      expect(sent.single.interactive, isTrue);

      responses.add(
        DesktopAppleMusicAuthorizeResponse(
          requestId: _otherRequestId(sent.single.requestId),
          authorized: false,
          failure: 'auth_failed',
        ),
      );
      responses.add(
        DesktopAppleMusicAuthorizeResponse(
          requestId: sent.single.requestId,
          authorized: true,
          userToken: 'user-tok',
          developerToken: '',
        ),
      );

      final result = await future;
      expect(
        result,
        isA<HostAuthorization>()
            .having((value) => value.token, 'token', 'user-tok')
            .having((value) => value.developerToken, 'developerToken', isNull),
      );
    });

    test('preserves non-empty developerToken', () async {
      final future = host.authorize();
      expect(sent.single.interactive, isFalse);
      responses.add(
        DesktopAppleMusicAuthorizeResponse(
          requestId: sent.single.requestId,
          authorized: true,
          userToken: 'user-tok',
          developerToken: 'dev-tok',
        ),
      );

      final result = await future;
      expect(
        result,
        isA<HostAuthorization>()
            .having((value) => value.token, 'token', 'user-tok')
            .having(
              (value) => value.developerToken,
              'developerToken',
              'dev-tok',
            ),
      );
    });

    final failureCases = <String?, HostAuthorizationFailure>{
      'no_supported_browser': HostAuthorizationFailure.unsupported,
      'unsupported_platform': HostAuthorizationFailure.unsupported,
      'account_unavailable': HostAuthorizationFailure.account,
      'no_active_subscription': HostAuthorizationFailure.account,
      'sign_in_required': HostAuthorizationFailure.refused,
      'auth_window_closed': HostAuthorizationFailure.refused,
      'auth_failed': HostAuthorizationFailure.refused,
      'auth_timeout': HostAuthorizationFailure.refused,
      'missing_developer_token': HostAuthorizationFailure.unavailable,
      'credential_store_failed': HostAuthorizationFailure.unavailable,
      'loopback_failed': HostAuthorizationFailure.unavailable,
      'browser_launch_failed': HostAuthorizationFailure.unavailable,
      'spawner_unavailable': HostAuthorizationFailure.unavailable,
      'host_stopped': HostAuthorizationFailure.unavailable,
      'unknown_code': HostAuthorizationFailure.noToken,
      null: HostAuthorizationFailure.noToken,
    };

    for (final entry in failureCases.entries) {
      test('maps failure ${entry.key ?? '<null>'} to ${entry.value.name}', () async {
        final future = host.authorize();
        responses.add(
          DesktopAppleMusicAuthorizeResponse(
            requestId: sent.last.requestId,
            authorized: false,
            failure: entry.key,
          ),
        );
        final result = await future;
        expect(
          result,
          isA<HostAuthorizationFailed>().having(
            (value) => value.failure,
            'failure',
            entry.value,
          ),
        );
      });
    }

    test('treats authorized true without userToken as noToken', () async {
      final future = host.authorize();
      responses.add(
        DesktopAppleMusicAuthorizeResponse(
          requestId: sent.single.requestId,
          authorized: true,
          userToken: '',
        ),
      );
      final result = await future;
      expect(
        result,
        isA<HostAuthorizationFailed>().having(
          (value) => value.failure,
          'failure',
          HostAuthorizationFailure.noToken,
        ),
      );
    });

    test('silent authorize times out after 10 seconds with TimeoutException', () {
      fakeAsync((async) {
        final localResponses =
            StreamController<DesktopAppleMusicAuthorizeResponse>.broadcast();
        final localChanges =
            StreamController<DesktopAppleMusicHostChanged>.broadcast();
        final localHost = DesktopAppleMusicHost(
          canAuthorize: true,
          canPlayHere: true,
          authorized: false,
          online: true,
          sendAuthorize: (_) {},
          authorizeResponses: localResponses.stream,
          hostChanges: localChanges.stream,
        );
        Object? caught;
        unawaited(
          localHost.authorize().then<void>(
            (_) {},
            onError: (Object error) => caught = error,
          ),
        );
        async.elapse(const Duration(seconds: 9));
        async.flushMicrotasks();
        expect(caught, isNull);
        async.elapse(const Duration(seconds: 2));
        async.flushMicrotasks();
        expect(caught, isA<TimeoutException>());
        localHost.dispose();
        unawaited(localResponses.close());
        unawaited(localChanges.close());
      });
    });

    test('interactive authorize waits beyond silent timeout', () {
      fakeAsync((async) {
        final localResponses =
            StreamController<DesktopAppleMusicAuthorizeResponse>.broadcast();
        final localChanges =
            StreamController<DesktopAppleMusicHostChanged>.broadcast();
        final localSent = <DesktopAppleMusicAuthorizeRequest>[];
        final localHost = DesktopAppleMusicHost(
          canAuthorize: true,
          canPlayHere: true,
          authorized: false,
          online: true,
          sendAuthorize: localSent.add,
          authorizeResponses: localResponses.stream,
          hostChanges: localChanges.stream,
        );
        HostAuthorizationResult? result;
        unawaited(
          localHost
              .authorize(interactive: true)
              .then((value) => result = value),
        );
        async.elapse(const Duration(seconds: 30));
        async.flushMicrotasks();
        expect(result, isNull);

        localResponses.add(
          DesktopAppleMusicAuthorizeResponse(
            requestId: localSent.single.requestId,
            authorized: true,
            userToken: 'late-token',
            developerToken: 'dev',
          ),
        );
        async.flushMicrotasks();
        expect(
          result,
          isA<HostAuthorization>().having(
            (value) => value.token,
            'token',
            'late-token',
          ),
        );
        localHost.dispose();
        unawaited(localResponses.close());
        unawaited(localChanges.close());
      });
    });

    test('returns unavailable when sendAuthorize throws', () async {
      final throwingHost = DesktopAppleMusicHost(
        canAuthorize: true,
        canPlayHere: true,
        authorized: false,
        online: true,
        sendAuthorize: (_) => throw StateError('boom'),
        authorizeResponses: responses.stream,
        hostChanges: changes.stream,
      );
      addTearDown(throwingHost.dispose);

      expect(
        await throwingHost.authorize(),
        isA<HostAuthorizationFailed>().having(
          (value) => value.failure,
          'failure',
          HostAuthorizationFailure.unavailable,
        ),
      );
    });
  });

  group('credentialRejected', () {
    late StreamController<DesktopAppleMusicCredentialRejectedResponse>
    responses;
    late StreamController<DesktopAppleMusicHostChanged> changes;
    late List<DesktopAppleMusicCredentialRejectedRequest> sent;
    late DesktopAppleMusicHost host;

    setUp(() {
      responses =
          StreamController<
            DesktopAppleMusicCredentialRejectedResponse
          >.broadcast();
      changes = StreamController<DesktopAppleMusicHostChanged>.broadcast();
      sent = [];
      host = DesktopAppleMusicHost(
        canAuthorize: true,
        canPlayHere: true,
        authorized: true,
        online: true,
        sendCredentialRejected: sent.add,
        credentialRejectedResponses: responses.stream,
        hostChanges: changes.stream,
      );
    });

    tearDown(() async {
      host.dispose();
      await responses.close();
      await changes.close();
    });

    test('matches requestId and returns developerTokenRefreshed', () async {
      final future = host.credentialRejected('apple-record');
      expect(sent.single.recordId, 'apple-record');
      responses.add(
        DesktopAppleMusicCredentialRejectedResponse(
          requestId: _otherRequestId(sent.single.requestId),
          developerTokenRefreshed: false,
          userTokenCleared: true,
        ),
      );
      responses.add(
        DesktopAppleMusicCredentialRejectedResponse(
          requestId: sent.single.requestId,
          developerTokenRefreshed: true,
          userTokenCleared: false,
        ),
      );
      expect(await future, isTrue);

      final second = host.credentialRejected('apple-record');
      responses.add(
        DesktopAppleMusicCredentialRejectedResponse(
          requestId: sent.last.requestId,
          developerTokenRefreshed: false,
          userTokenCleared: true,
        ),
      );
      expect(await second, isFalse);
    });

    test('returns false after 15 second timeout', () {
      fakeAsync((async) {
        final localResponses =
            StreamController<
              DesktopAppleMusicCredentialRejectedResponse
            >.broadcast();
        final localChanges =
            StreamController<DesktopAppleMusicHostChanged>.broadcast();
        final localHost = DesktopAppleMusicHost(
          canAuthorize: true,
          canPlayHere: true,
          authorized: true,
          online: true,
          sendCredentialRejected: (_) {},
          credentialRejectedResponses: localResponses.stream,
          hostChanges: localChanges.stream,
        );
        bool? result;
        unawaited(
          localHost
              .credentialRejected('apple-record')
              .then((value) => result = value),
        );
        async.elapse(const Duration(seconds: 14));
        async.flushMicrotasks();
        expect(result, isNull);
        async.elapse(const Duration(seconds: 2));
        async.flushMicrotasks();
        expect(result, isFalse);
        localHost.dispose();
        unawaited(localResponses.close());
        unawaited(localChanges.close());
      });
    });
  });

  group('host changes and dispose', () {
    test('updates state and emits accessLost and networkBack transitions', () async {
      final changes = StreamController<DesktopAppleMusicHostChanged>.broadcast();
      final host = DesktopAppleMusicHost(
        canAuthorize: true,
        canPlayHere: true,
        authorized: true,
        online: true,
        hostChanges: changes.stream,
      );
      var lost = 0;
      var back = 0;
      final lostSub = host.accessLost.listen((_) => lost++);
      final backSub = host.networkBack.listen((_) => back++);
      addTearDown(lostSub.cancel);
      addTearDown(backSub.cancel);
      addTearDown(changes.close);

      // Staying online does not emit networkBack.
      changes.add(
        const DesktopAppleMusicHostChanged(
          authorized: true,
          canPlay: true,
          online: true,
          accessLost: false,
          networkBack: false,
        ),
      );
      // Explicit networkBack fires even if previously online.
      changes.add(
        const DesktopAppleMusicHostChanged(
          authorized: true,
          canPlay: true,
          online: true,
          accessLost: false,
          networkBack: true,
        ),
      );
      // Going offline updates state and emits neither.
      changes.add(
        const DesktopAppleMusicHostChanged(
          authorized: false,
          canPlay: false,
          online: false,
          accessLost: true,
          networkBack: false,
        ),
      );
      await pumpEventQueue();
      expect(host.authorized, isFalse);
      expect(host.canPlayHere, isFalse);
      expect(host.online, isFalse);
      expect(lost, 1);
      expect(back, 1);

      // Transitioning from offline to online fires networkBack even when flag is false.
      changes.add(
        const DesktopAppleMusicHostChanged(
          authorized: true,
          canPlay: true,
          online: true,
          accessLost: false,
          networkBack: false,
        ),
      );
      await pumpEventQueue();
      expect(host.authorized, isTrue);
      expect(host.canPlayHere, isTrue);
      expect(host.online, isTrue);
      expect(lost, 1);
      expect(back, 2);

      // Events after dispose are ignored safely.
      host.dispose();
      changes.add(
        const DesktopAppleMusicHostChanged(
          authorized: false,
          canPlay: false,
          online: false,
          accessLost: true,
          networkBack: true,
        ),
      );
      await pumpEventQueue();
      expect(lost, 1);
      expect(back, 2);
    });
  });
}
