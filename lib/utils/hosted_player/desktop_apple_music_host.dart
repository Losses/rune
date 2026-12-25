import 'dart:async';

import '../../bindings/bindings.dart';
import '../api/ensure_node_initialized.dart';
import '../logger.dart';
import 'hosted_player.dart';

/// Adapts the resident Rust desktop Apple Music host to Dart's sign-in and
/// network reporting interfaces.
///
/// This host intentionally does not implement [SelfReportingHost]: playback
/// commands, events, `hostReady`, and `networkState` connect directly inside
/// `native/hub`.
class DesktopAppleMusicHost
    implements ManagedSignInHost, NetworkReportingHost {
  DesktopAppleMusicHost({
    required bool canAuthorize,
    required bool canPlayHere,
    required bool authorized,
    required bool online,
    void Function(DesktopAppleMusicAuthorizeRequest)? sendAuthorize,
    Stream<DesktopAppleMusicAuthorizeResponse>? authorizeResponses,
    void Function(DesktopAppleMusicCredentialRejectedRequest)?
    sendCredentialRejected,
    Stream<DesktopAppleMusicCredentialRejectedResponse>?
    credentialRejectedResponses,
    Stream<DesktopAppleMusicHostChanged>? hostChanges,
  }) : _canAuthorize = canAuthorize,
       _canPlayHere = canPlayHere,
       _authorized = authorized,
       _online = online,
       _sendAuthorize = sendAuthorize ?? _defaultSendAuthorize,
       _authorizeResponses =
           authorizeResponses ??
           DesktopAppleMusicAuthorizeResponse.rustSignalStream.map(
             (pack) => pack.message,
           ),
       _sendCredentialRejected =
           sendCredentialRejected ?? _defaultSendCredentialRejected,
       _credentialRejectedResponses =
           credentialRejectedResponses ??
           DesktopAppleMusicCredentialRejectedResponse.rustSignalStream.map(
             (pack) => pack.message,
           ) {
    final changes =
        hostChanges ??
        DesktopAppleMusicHostChanged.rustSignalStream.map(
          (pack) => pack.message,
        );
    _changesSubscription = changes.listen(_onHostChanged);
  }

  static const _silentAuthorizeTimeout = Duration(seconds: 10);
  static const _credentialRejectedTimeout = Duration(seconds: 15);
  static int _nextRequestId = 1;

  static Uint64 _allocateRequestId() =>
      Uint64.fromBigInt(BigInt.from(_nextRequestId++));

  static void _defaultSendStatus(DesktopAppleMusicStatusRequest request) =>
      request.sendSignalToRust();

  static void _defaultSendAuthorize(
    DesktopAppleMusicAuthorizeRequest request,
  ) => request.sendSignalToRust();

  static void _defaultSendCredentialRejected(
    DesktopAppleMusicCredentialRejectedRequest request,
  ) => request.sendSignalToRust();

  static Future<bool> _nodeReadyImmediately() => Future<bool>.value(true);

  /// Queries the resident desktop host and returns an adapter when it reports
  /// `available == true`, or `null` when unavailable or timed out.
  ///
  /// Waits for any in-flight node initialization before starting [timeout] so a
  /// slow startup or recovery does not prematurely discard the Linux adapter.
  static Future<DesktopAppleMusicHost?> registerIfAvailable({
    Duration timeout = const Duration(seconds: 2),
    Future<bool> Function()? waitForNode,
    void Function(DesktopAppleMusicStatusRequest)? sendStatus,
    Stream<DesktopAppleMusicStatusResponse>? statusResponses,
    void Function(DesktopAppleMusicAuthorizeRequest)? sendAuthorize,
    Stream<DesktopAppleMusicAuthorizeResponse>? authorizeResponses,
    void Function(DesktopAppleMusicCredentialRejectedRequest)?
    sendCredentialRejected,
    Stream<DesktopAppleMusicCredentialRejectedResponse>?
    credentialRejectedResponses,
    Stream<DesktopAppleMusicHostChanged>? hostChanges,
  }) async {
    final wait =
        waitForNode ??
        (sendStatus == null ? ensureNodeInitialized : _nodeReadyImmediately);
    if (!await wait()) return null;

    final requestId = _allocateRequestId();
    final responses =
        statusResponses ??
        DesktopAppleMusicStatusResponse.rustSignalStream.map(
          (pack) => pack.message,
        );
    final sender = sendStatus ?? _defaultSendStatus;
    try {
      final response = await _request<DesktopAppleMusicStatusResponse>(
        responses: responses,
        responseId: (message) => message.requestId,
        requestId: requestId,
        send: () => sender(DesktopAppleMusicStatusRequest(requestId: requestId)),
        timeout: timeout,
      );
      if (!response.available) return null;
      return DesktopAppleMusicHost(
        canAuthorize: response.canAuthorize,
        canPlayHere: response.canPlay,
        authorized: response.authorized,
        online: response.online,
        sendAuthorize: sendAuthorize,
        authorizeResponses: authorizeResponses,
        sendCredentialRejected: sendCredentialRejected,
        credentialRejectedResponses: credentialRejectedResponses,
        hostChanges: hostChanges,
      );
    } on TimeoutException {
      return null;
    } catch (error) {
      logger.w('Desktop Apple Music status failed: ${error.runtimeType}');
      return null;
    }
  }

  /// Maps a Rust desktop host authorization failure code to
  /// [HostAuthorizationFailure].
  static HostAuthorizationFailure mapAuthorizationFailure(String? failure) =>
      switch (failure) {
        'no_supported_browser' ||
        'unsupported_platform' => HostAuthorizationFailure.unsupported,
        'account_unavailable' ||
        'no_active_subscription' => HostAuthorizationFailure.account,
        'sign_in_required' ||
        'auth_window_closed' ||
        'auth_failed' ||
        'auth_timeout' => HostAuthorizationFailure.refused,
        'missing_developer_token' ||
        'credential_store_failed' ||
        'loopback_failed' ||
        'browser_launch_failed' ||
        'spawner_unavailable' ||
        'host_stopped' => HostAuthorizationFailure.unavailable,
        _ => HostAuthorizationFailure.noToken,
      };

  final void Function(DesktopAppleMusicAuthorizeRequest) _sendAuthorize;
  final Stream<DesktopAppleMusicAuthorizeResponse> _authorizeResponses;
  final void Function(DesktopAppleMusicCredentialRejectedRequest)
  _sendCredentialRejected;
  final Stream<DesktopAppleMusicCredentialRejectedResponse>
  _credentialRejectedResponses;

  final _accessLost = StreamController<void>.broadcast();
  final _networkBack = StreamController<void>.broadcast();
  StreamSubscription<DesktopAppleMusicHostChanged>? _changesSubscription;
  bool _disposed = false;

  final bool _canAuthorize;
  bool _canPlayHere;
  bool _authorized;
  bool _online;

  /// Whether the host last reported authorization.
  bool get authorized => _authorized;

  @override
  bool get allowInteractiveStartupPrompt => false;

  @override
  bool get canAuthorize => _canAuthorize;

  @override
  bool get canPlayHere => _canPlayHere;

  @override
  bool? get online => _online;

  @override
  Stream<void> get accessLost => _accessLost.stream;

  @override
  Stream<void> get networkBack => _networkBack.stream;

  @override
  void handle(
    Map<String, dynamic> command,
    void Function(Map<String, dynamic>) emit,
  ) {
    // Commands and events stay in-process inside `native/hub`.
  }

  @override
  Future<HostAuthorizationResult> authorize({bool interactive = false}) async {
    const unavailable = HostAuthorizationFailed(
      HostAuthorizationFailure.unavailable,
    );
    final requestId = _allocateRequestId();
    try {
      final response = await _request<DesktopAppleMusicAuthorizeResponse>(
        responses: _authorizeResponses,
        responseId: (message) => message.requestId,
        requestId: requestId,
        send: () => _sendAuthorize(
          DesktopAppleMusicAuthorizeRequest(
            requestId: requestId,
            interactive: interactive,
          ),
        ),
        timeout: interactive ? null : _silentAuthorizeTimeout,
      );
      final userToken = response.userToken;
      if (response.authorized && userToken != null && userToken.isNotEmpty) {
        final devToken = response.developerToken;
        return HostAuthorization(
          token: userToken,
          developerToken: devToken != null && devToken.isNotEmpty
              ? devToken
              : null,
        );
      }
      return HostAuthorizationFailed(mapAuthorizationFailure(response.failure));
    } on TimeoutException {
      rethrow;
    } catch (error) {
      logger.w(
        'Desktop Apple Music authorization failed: ${error.runtimeType}',
      );
      return unavailable;
    }
  }

  @override
  Future<bool> credentialRejected(String recordId) async {
    final requestId = _allocateRequestId();
    try {
      final response =
          await _request<DesktopAppleMusicCredentialRejectedResponse>(
            responses: _credentialRejectedResponses,
            responseId: (message) => message.requestId,
            requestId: requestId,
            send: () => _sendCredentialRejected(
              DesktopAppleMusicCredentialRejectedRequest(
                requestId: requestId,
                recordId: recordId,
              ),
            ),
            timeout: _credentialRejectedTimeout,
          );
      return response.developerTokenRefreshed;
    } on TimeoutException {
      return false;
    } catch (error) {
      logger.w(
        'Desktop Apple Music credential rejection failed: ${error.runtimeType}',
      );
      return false;
    }
  }

  void _onHostChanged(DesktopAppleMusicHostChanged event) {
    if (_disposed) return;
    final back = event.networkBack || (!_online && event.online);
    _authorized = event.authorized;
    _canPlayHere = event.canPlay;
    _online = event.online;
    if (event.accessLost && !_accessLost.isClosed) {
      _accessLost.add(null);
    }
    if (back && !_networkBack.isClosed) {
      _networkBack.add(null);
    }
  }

  /// Cancels the host-change subscription and closes notification streams.
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    unawaited(_changesSubscription?.cancel());
    _changesSubscription = null;
    unawaited(_accessLost.close());
    unawaited(_networkBack.close());
  }

  static Future<T> _request<T>({
    required Stream<T> responses,
    required Uint64 Function(T response) responseId,
    required Uint64 requestId,
    required void Function() send,
    Duration? timeout,
  }) async {
    final completer = Completer<T>();
    late final StreamSubscription<T> subscription;
    subscription = responses.listen(
      (response) {
        if (completer.isCompleted || responseId(response) != requestId) return;
        completer.complete(response);
      },
      onError: (Object error, StackTrace stackTrace) {
        if (!completer.isCompleted) {
          completer.completeError(error, stackTrace);
        }
      },
      onDone: () {
        if (!completer.isCompleted) {
          completer.completeError(
            StateError('Desktop Apple Music host response stream closed'),
          );
        }
      },
    );
    try {
      send();
      final future = completer.future;
      return timeout == null ? await future : await future.timeout(timeout);
    } finally {
      unawaited(subscription.cancel());
    }
  }
}
